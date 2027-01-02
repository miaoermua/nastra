//! Built-in TLS: device CA, leaf issuance, certificate import and the HTTPS /
//! redirect listeners (`docs/api.md` "证书与 TLS").
//!
//! Files live under `/var/lib/nastra/certs` (override with
//! `NASTRA_CERTS_DIR` for development and tests):
//!
//! - `ca.crt` / `ca.key` — per-device root CA, generated on first use and
//!   kept for a long time; this is the identity fingerprint an app pins.
//! - `server.crt` / `server.key` — leaf certificate signed by the device CA.
//!   SAN covers the host name, loopback and every local interface address;
//!   it is re-issued automatically when it is within 30 days of expiry or
//!   when a local address is missing from its SAN.
//! - `imported.crt` / `imported.key` — a user-supplied certificate; when
//!   present it is served instead of the self-signed leaf and is never
//!   modified by Nastra.
//!
//! Private keys are written with mode 0600 inside a 0700 directory. The TLS
//! listener resolves the current certificate from memory so rotation and
//! import take effect without restarting the process.

use axum::Router;
use axum::extract::{Extension, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PKCS_ECDSA_P256_SHA256,
};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tracing::{info, warn};
use x509_parser::prelude::{FromDer, GeneralName, X509Certificate};

/// Default certificate directory (`docs/config.md`).
pub const DEFAULT_CERTS_DIR: &str = "/var/lib/nastra/certs";
/// Environment override for the certificate directory.
pub const CERTS_DIR_ENV: &str = "NASTRA_CERTS_DIR";
/// Settings key: whether the HTTPS listener is enabled.
pub const SETTING_HTTPS_ENABLED: &str = "tls.https_enabled";
/// Settings key: whether ports 80/443 redirect to the panel ports.
pub const SETTING_REDIRECT_ENABLED: &str = "tls.redirect_enabled";
/// Leaf lifetime for self-signed certificates (iOS caps at 825 days).
pub const LEAF_VALIDITY_DAYS: i64 = 825;
/// Device CA lifetime.
pub const CA_VALIDITY_DAYS: i64 = 3650;
/// Self-signed leaves are re-issued when fewer than this many days remain.
pub const RENEW_BEFORE_DAYS: i64 = 30;
/// Standard HTTP port used for the optional redirect.
pub const REDIRECT_HTTP_PORT: u16 = 80;
/// Standard HTTPS port used for the optional redirect.
pub const REDIRECT_HTTPS_PORT: u16 = 443;
/// Hours between maintenance passes (renewal / SAN checks).
pub const MAINTENANCE_INTERVAL_HOURS: u64 = 6;

const CA_CERT: &str = "ca.crt";
const CA_KEY: &str = "ca.key";
const SERVER_CERT: &str = "server.crt";
const SERVER_KEY: &str = "server.key";
const IMPORTED_CERT: &str = "imported.crt";
const IMPORTED_KEY: &str = "imported.key";

/// Resolve the certificate directory: `NASTRA_CERTS_DIR`, else the default.
pub fn certs_dir() -> PathBuf {
    std::env::var_os(CERTS_DIR_ENV)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CERTS_DIR))
}

/// One parsed view of the certificate currently served.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CertInfo {
    /// `self_signed` (issued by the device CA) or `imported`.
    pub source: String,
    /// Common name / first DNS SAN, used as the row title.
    pub domain: String,
    /// Human-readable issuer (`CN=...; O=...`).
    pub issuer: String,
    /// Unix timestamp (seconds) of `notBefore`.
    pub not_before: i64,
    /// Unix timestamp (seconds) of `notAfter`.
    pub expires_at: i64,
    /// Whole days until expiry (negative when already expired).
    pub days_left: i64,
    /// True when Nastra re-issues this certificate automatically.
    pub auto_renew: bool,
    /// DNS names in the SAN extension.
    pub dns_names: Vec<String>,
    /// IP addresses in the SAN extension.
    pub ip_addresses: Vec<String>,
    /// SHA-256 of the device CA certificate (self-signed only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ca_fingerprint: Option<String>,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[allow(deprecated)] // ring provider: no aws-lc-rs build dependency, PQ suites unused
fn provider() -> CryptoProvider {
    rustls::crypto::ring::default_provider()
}

fn io_err(context: &str, error: impl fmt::Display) -> String {
    format!("{context}: {error}")
}

fn ensure_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| io_err("cannot create certificate directory", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn atomic_write(path: &Path, data: &[u8], mode: u32) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "certificate path has no parent directory".to_string())?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "invalid certificate file name".to_string())?;
    let tmp = parent.join(format!(".{name}.tmp"));
    {
        use std::io::Write;
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        options.mode(mode);
        let mut file = options
            .open(&tmp)
            .map_err(|e| io_err("cannot write certificate file", e))?;
        file.write_all(data)
            .map_err(|e| io_err("cannot write certificate file", e))?;
        let _ = file.sync_all();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode));
    }
    std::fs::rename(&tmp, path).map_err(|e| io_err("cannot replace certificate file", e))
}

fn read_optional(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn host_name() -> String {
    if let Some(name) = sysinfo::System::host_name()
        && !name.trim().is_empty()
    {
        return name.trim().to_string();
    }
    if let Ok(name) = std::env::var("HOSTNAME")
        && !name.trim().is_empty()
    {
        return name.trim().to_string();
    }
    "localhost".to_string()
}

/// DNS/IP names a self-signed leaf should cover on this host: the host name,
/// `localhost`, loopback addresses and every local interface address.
pub fn desired_sans() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut push = |value: String| {
        if !value.is_empty() && !names.contains(&value) {
            names.push(value);
        }
    };
    let host = host_name();
    push(host);
    push("localhost".to_string());
    push("127.0.0.1".to_string());
    push("::1".to_string());
    if let Ok(interfaces) = nastra_platform::list_interfaces(&nastra_platform::SystemRunner) {
        for iface in interfaces {
            for address in iface.addresses {
                if let Some(ip) = address.split('/').next()
                    && ip.parse::<IpAddr>().is_ok()
                {
                    push(ip.to_string());
                }
            }
        }
    }
    names
}

fn split_names(names: &[String]) -> (Vec<String>, Vec<String>) {
    let mut dns = Vec::new();
    let mut ips = Vec::new();
    for name in names {
        if name.parse::<IpAddr>().is_ok() {
            ips.push(name.clone());
        } else {
            dns.push(name.clone());
        }
    }
    (dns, ips)
}

/// `CertificateParams::new` accepts DNS names and IP literals; anything else
/// is rejected before touching disk.
fn validate_san(name: &str) -> Result<(), String> {
    if name.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    if name.is_empty()
        || name.len() > 253
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return Err(format!("invalid SAN entry: {name}"));
    }
    Ok(())
}

fn create_ca(dir: &Path) -> Result<(), String> {
    let host = host_name();
    let mut params =
        CertificateParams::new(Vec::new()).map_err(|e| io_err("cannot build CA params", e))?;
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params
        .distinguished_name
        .push(DnType::OrganizationName, "Nastra");
    params
        .distinguished_name
        .push(DnType::CommonName, format!("Nastra Device CA ({host})"));
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(CA_VALIDITY_DAYS);
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .map_err(|e| io_err("cannot generate CA key", e))?;
    let cert = params
        .self_signed(&key)
        .map_err(|e| io_err("cannot sign device CA", e))?;
    atomic_write(&dir.join(CA_KEY), key.serialize_pem().as_bytes(), 0o600)?;
    atomic_write(&dir.join(CA_CERT), cert.pem().as_bytes(), 0o644)?;
    Ok(())
}

fn issue_leaf(dir: &Path, sans: &[String]) -> Result<(), String> {
    for name in sans {
        validate_san(name)?;
    }
    let ca_pem = read_optional(&dir.join(CA_CERT))
        .ok_or_else(|| "device CA certificate is missing".to_string())?;
    let ca_key_pem =
        read_optional(&dir.join(CA_KEY)).ok_or_else(|| "device CA key is missing".to_string())?;
    let ca_key = KeyPair::from_pem(&ca_key_pem).map_err(|e| io_err("invalid device CA key", e))?;
    let issuer = Issuer::from_ca_cert_pem(&ca_pem, ca_key)
        .map_err(|e| io_err("invalid device CA certificate", e))?;
    let mut params =
        CertificateParams::new(sans.to_vec()).map_err(|e| io_err("invalid SAN list", e))?;
    let common_name = sans
        .iter()
        .find(|name| name.parse::<IpAddr>().is_err())
        .cloned()
        .unwrap_or_else(|| "Nastra".to_string());
    params
        .distinguished_name
        .push(DnType::OrganizationName, "Nastra");
    params
        .distinguished_name
        .push(DnType::CommonName, common_name);
    params.is_ca = IsCa::ExplicitNoCa;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.use_authority_key_identifier_extension = true;
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(LEAF_VALIDITY_DAYS);
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .map_err(|e| io_err("cannot generate leaf key", e))?;
    let cert = params
        .signed_by(&key, &issuer)
        .map_err(|e| io_err("cannot sign leaf certificate", e))?;
    atomic_write(&dir.join(SERVER_KEY), key.serialize_pem().as_bytes(), 0o600)?;
    atomic_write(&dir.join(SERVER_CERT), cert.pem().as_bytes(), 0o644)?;
    Ok(())
}

fn ca_healthy(dir: &Path) -> bool {
    let (Some(cert), Some(key)) = (
        read_optional(&dir.join(CA_CERT)),
        read_optional(&dir.join(CA_KEY)),
    ) else {
        return false;
    };
    let cert_ok = parse_first_cert(&cert)
        .map(|(der, _)| {
            X509Certificate::from_der(&der)
                .map(|(_, parsed)| parsed.validity().not_after.timestamp() > now_unix())
                .unwrap_or(false)
        })
        .unwrap_or(false);
    cert_ok && KeyPair::from_pem(&key).is_ok()
}

fn imported_active(dir: &Path) -> bool {
    dir.join(IMPORTED_CERT).exists() && dir.join(IMPORTED_KEY).exists()
}

fn sanitize_pem(pem: &str) -> String {
    let mut text = pem.trim().to_string();
    text.push('\n');
    text
}

fn parse_all_certs(pem: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    let mut reader = std::io::Cursor::new(pem.as_bytes());
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| io_err("cannot parse certificate PEM", e))?;
    if certs.is_empty() {
        return Err("no CERTIFICATE block found in PEM".to_string());
    }
    Ok(certs)
}

fn parse_first_cert(pem: &str) -> Result<(CertificateDer<'static>, String), String> {
    let mut certs = parse_all_certs(pem)?;
    if certs.is_empty() {
        return Err("no CERTIFICATE block found in PEM".to_string());
    }
    let first = certs.remove(0);
    Ok((first, pem.to_string()))
}

fn parse_key(pem: &str) -> Result<PrivateKeyDer<'static>, String> {
    let mut reader = std::io::Cursor::new(pem.as_bytes());
    rustls_pemfile::private_key(&mut reader)
        .map_err(|e| io_err("cannot parse private key PEM", e))?
        .ok_or_else(|| "no PRIVATE KEY block found in PEM".to_string())
}

fn build_certified_key(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<CertifiedKey, String> {
    CertifiedKey::from_der(chain, key, &provider())
        .map_err(|e| io_err("certificate and private key are not usable together", e))
}

fn load_self_signed_key(dir: &Path) -> Result<CertifiedKey, String> {
    let leaf_pem = read_optional(&dir.join(SERVER_CERT))
        .ok_or_else(|| "self-signed leaf certificate is missing".to_string())?;
    let ca_pem =
        read_optional(&dir.join(CA_CERT)).ok_or_else(|| "device CA is missing".to_string())?;
    let key_pem =
        read_optional(&dir.join(SERVER_KEY)).ok_or_else(|| "leaf key is missing".to_string())?;
    let leaf = parse_all_certs(&leaf_pem)?
        .into_iter()
        .next()
        .ok_or_else(|| "leaf certificate is empty".to_string())?;
    let ca = parse_all_certs(&ca_pem)?
        .into_iter()
        .next()
        .ok_or_else(|| "device CA certificate is empty".to_string())?;
    let key = parse_key(&key_pem)?;
    build_certified_key(vec![leaf, ca], key)
}

fn load_imported_key(dir: &Path) -> Result<CertifiedKey, String> {
    let cert_pem = read_optional(&dir.join(IMPORTED_CERT))
        .ok_or_else(|| "imported certificate is missing".to_string())?;
    let key_pem = read_optional(&dir.join(IMPORTED_KEY))
        .ok_or_else(|| "imported key is missing".to_string())?;
    let chain = parse_all_certs(&cert_pem)?;
    let key = parse_key(&key_pem)?;
    build_certified_key(chain, key)
}

/// Load the active certificate as a rustls signing identity.
pub fn load_active_key(dir: &Path) -> Result<Option<CertifiedKey>, String> {
    if imported_active(dir) {
        return load_imported_key(dir).map(Some);
    }
    if dir.join(SERVER_CERT).exists() && dir.join(SERVER_KEY).exists() {
        return load_self_signed_key(dir).map(Some);
    }
    Ok(None)
}

/// Issue the self-signed leaf when it is missing, unreadable, within the
/// renewal window or missing a desired SAN entry. Returns true when a new
/// leaf was written.
fn refresh_self_signed_leaf(dir: &Path, desired: &[String]) -> Result<bool, String> {
    let needs = match read_optional(&dir.join(SERVER_CERT)) {
        None => true,
        Some(pem) => match parse_all_certs(&pem)
            .ok()
            .and_then(|certs| certs.into_iter().next())
        {
            Some(der) => {
                let info = cert_info_from_der(&der, "self_signed", None)?;
                let (want_dns, want_ips) = split_names(desired);
                let missing_dns = want_dns.iter().any(|n| !info.dns_names.contains(n));
                let missing_ip = want_ips.iter().any(|n| !info.ip_addresses.contains(n));
                missing_dns
                    || missing_ip
                    || info.expires_at - now_unix() < RENEW_BEFORE_DAYS * 86_400
                    || !dir.join(SERVER_KEY).exists()
            }
            None => true,
        },
    };
    if needs {
        issue_leaf(dir, desired)?;
    }
    Ok(needs)
}

/// Make sure a usable certificate exists: imported files win when present,
/// otherwise the device CA and leaf are created or refreshed as needed.
pub fn ensure_bootstrap(dir: &Path) -> Result<(), String> {
    ensure_dir(dir)?;
    if imported_active(dir) {
        // Validate the imported pair still loads; never modify it.
        load_imported_key(dir)?;
        return Ok(());
    }
    if !ca_healthy(dir) {
        create_ca(dir)?;
    }
    refresh_self_signed_leaf(dir, &desired_sans())?;
    Ok(())
}

/// Switch to the self-signed certificate, optionally re-issuing the leaf.
/// The device CA (and therefore its fingerprint) is kept unless it is broken.
pub fn use_self_signed(dir: &Path, regenerate: bool) -> Result<CertInfo, String> {
    ensure_dir(dir)?;
    for name in [IMPORTED_CERT, IMPORTED_KEY] {
        let path = dir.join(name);
        if path.exists() {
            std::fs::remove_file(&path)
                .map_err(|e| io_err("cannot remove imported certificate", e))?;
        }
    }
    if !ca_healthy(dir) {
        create_ca(dir)?;
    }
    let sans = desired_sans();
    if regenerate {
        issue_leaf(dir, &sans)?;
    } else {
        refresh_self_signed_leaf(dir, &sans)?;
    }
    load_info(dir)?.ok_or_else(|| "self-signed certificate was not created".to_string())
}

/// Validate and store a user-supplied certificate and key. The files are
/// never rewritten afterwards; the active source becomes `imported`.
pub fn import_cert(dir: &Path, cert_pem: &str, key_pem: &str) -> Result<CertInfo, String> {
    ensure_dir(dir)?;
    let cert_pem = sanitize_pem(cert_pem);
    let key_pem = sanitize_pem(key_pem);
    let chain = parse_all_certs(&cert_pem)?;
    let key = parse_key(&key_pem)?;
    // Rejects mismatched key pairs and unsupported key types up front.
    let certified = build_certified_key(chain.clone(), key)?;
    let info = cert_info_from_der(
        certified
            .end_entity_cert()
            .map_err(|e| io_err("certificate missing", e))?,
        "imported",
        None,
    )?;
    if info.expires_at <= now_unix() {
        return Err("certificate is already expired".to_string());
    }
    atomic_write(&dir.join(IMPORTED_KEY), key_pem.as_bytes(), 0o600)?;
    atomic_write(&dir.join(IMPORTED_CERT), cert_pem.as_bytes(), 0o644)?;
    Ok(info)
}

fn name_to_string(name: &x509_parser::x509::X509Name<'_>) -> String {
    let common: Vec<&str> = name
        .iter_common_name()
        .filter_map(|attr| attr.as_str().ok())
        .collect();
    let organization: Vec<&str> = name
        .iter_organization()
        .filter_map(|attr| attr.as_str().ok())
        .collect();
    let mut parts = Vec::new();
    if !common.is_empty() {
        parts.push(format!("CN={}", common.join(", ")));
    }
    if !organization.is_empty() {
        parts.push(format!("O={}", organization.join(", ")));
    }
    if parts.is_empty() {
        name.to_string()
    } else {
        parts.join("; ")
    }
}

fn cert_info_from_der(
    der: &CertificateDer<'_>,
    source: &str,
    ca_fingerprint: Option<String>,
) -> Result<CertInfo, String> {
    let (_, cert) =
        X509Certificate::from_der(der).map_err(|e| io_err("cannot parse certificate", e))?;
    let mut dns_names = Vec::new();
    let mut ip_addresses = Vec::new();
    if let Ok(Some(san)) = cert.subject_alternative_name() {
        for name in &san.value.general_names {
            match name {
                GeneralName::DNSName(dns) => dns_names.push((*dns).to_string()),
                GeneralName::IPAddress(bytes) => {
                    let ip = match bytes.len() {
                        4 => {
                            let mut octets = [0u8; 4];
                            octets.copy_from_slice(bytes);
                            Some(IpAddr::from(octets))
                        }
                        16 => {
                            let mut octets = [0u8; 16];
                            octets.copy_from_slice(bytes);
                            Some(IpAddr::from(octets))
                        }
                        _ => None,
                    };
                    if let Some(ip) = ip {
                        ip_addresses.push(ip.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    let common_name = cert
        .subject()
        .iter_common_name()
        .filter_map(|attr| attr.as_str().ok())
        .next()
        .map(str::to_string);
    let domain = dns_names
        .first()
        .cloned()
        .or(common_name)
        .or_else(|| ip_addresses.first().cloned())
        .unwrap_or_else(|| "certificate".to_string());
    let not_before = cert.validity().not_before.timestamp();
    let expires_at = cert.validity().not_after.timestamp();
    let now = now_unix();
    Ok(CertInfo {
        source: source.to_string(),
        domain,
        issuer: name_to_string(cert.issuer()),
        not_before,
        expires_at,
        days_left: (expires_at - now) / 86_400,
        auto_renew: source == "self_signed",
        dns_names,
        ip_addresses,
        ca_fingerprint,
    })
}

fn ca_fingerprint(dir: &Path) -> Option<String> {
    let pem = read_optional(&dir.join(CA_CERT))?;
    let der = parse_all_certs(&pem).ok()?.into_iter().next()?;
    let digest = Sha256::digest(&der);
    Some(
        digest
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<Vec<_>>()
            .join(":"),
    )
}

/// Parse the certificate currently served, if any.
pub fn load_info(dir: &Path) -> Result<Option<CertInfo>, String> {
    if imported_active(dir) {
        let pem = read_optional(&dir.join(IMPORTED_CERT))
            .ok_or_else(|| "imported certificate is missing".to_string())?;
        let chain = parse_all_certs(&pem)?;
        let info = cert_info_from_der(&chain[0], "imported", None)?;
        return Ok(Some(info));
    }
    let Some(pem) = read_optional(&dir.join(SERVER_CERT)) else {
        return Ok(None);
    };
    let Some(leaf) = parse_all_certs(&pem)?.into_iter().next() else {
        return Ok(None);
    };
    let info = cert_info_from_der(&leaf, "self_signed", ca_fingerprint(dir))?;
    Ok(Some(info))
}

/// PEM of the device CA certificate for download / device trust.
pub fn ca_pem(dir: &Path) -> Option<String> {
    read_optional(&dir.join(CA_CERT))
}

/* ── runtime: dynamic resolver + listener manager ───────────────────────── */

/// Dynamic certificate resolver shared by every TLS listener.
#[derive(Default)]
pub struct CertResolver {
    current: RwLock<Option<Arc<CertifiedKey>>>,
}

impl fmt::Debug for CertResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CertResolver")
            .field(
                "loaded",
                &self.current.read().map(|c| c.is_some()).unwrap_or(false),
            )
            .finish()
    }
}

impl CertResolver {
    /// Replace the certificate served for new handshakes.
    pub fn set(&self, key: Option<CertifiedKey>) {
        *self.current.write().unwrap() = key.map(Arc::new);
    }
}

impl ResolvesServerCert for CertResolver {
    fn resolve(&self, _client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.current.read().unwrap().clone()
    }
}

/// Persisted TLS toggles (`settings` table).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TlsSettings {
    /// Bind the HTTPS listener on `server.https.listen`.
    pub https_enabled: bool,
    /// Bind ports 80/443 redirecting to the panel ports (only effective while
    /// HTTPS is enabled).
    pub redirect_enabled: bool,
}

impl Default for TlsSettings {
    fn default() -> Self {
        Self {
            https_enabled: true,
            redirect_enabled: false,
        }
    }
}

/// Listen addresses resolved from `nastra.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub http_listen: String,
    pub https_listen: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            http_listen: crate::config::DEFAULT_LISTEN.to_string(),
            https_listen: crate::config::DEFAULT_HTTPS_LISTEN.to_string(),
        }
    }
}

/// State of one listener slot surfaced to the settings UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListenerSlot {
    /// `running`, `disabled` or `error`.
    pub state: String,
    pub addr: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ListenerSlot {
    fn disabled(addr: impl Into<String>) -> Self {
        Self {
            state: "disabled".to_string(),
            addr: addr.into(),
            error: None,
        }
    }
    fn running(addr: impl Into<String>) -> Self {
        Self {
            state: "running".to_string(),
            addr: addr.into(),
            error: None,
        }
    }
    fn error(addr: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            state: "error".to_string(),
            addr: addr.into(),
            error: Some(error.into()),
        }
    }
}

/// Listener states inside `GET/PUT /api/v1/network/tls`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListenerStatuses {
    pub https: ListenerSlot,
    pub redirect_http: ListenerSlot,
    pub redirect_https: ListenerSlot,
}

/// Response body of `GET/PUT /api/v1/network/tls`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlsStatus {
    pub https_enabled: bool,
    pub redirect_enabled: bool,
    pub http_listen: String,
    pub https_listen: String,
    pub http_port: u16,
    pub https_port: u16,
    pub listeners: ListenerStatuses,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub certificate: Option<CertInfo>,
}

#[derive(Default)]
struct ListenerTasks {
    https: Option<JoinHandle<()>>,
    redirect_http: Option<JoinHandle<()>>,
    redirect_https: Option<JoinHandle<()>>,
}

/// Owns the certificate directory view, the dynamic resolver and the optional
/// HTTPS / redirect listeners. The plain HTTP listener is run by `main`.
pub struct TlsManager {
    certs_dir: RwLock<PathBuf>,
    resolver: Arc<CertResolver>,
    settings: RwLock<TlsSettings>,
    endpoints: RwLock<Endpoints>,
    app: RwLock<Option<Router>>,
    statuses: RwLock<ListenerStatuses>,
    tasks: tokio::sync::Mutex<ListenerTasks>,
}

fn port_of(addr: &str) -> u16 {
    addr.parse::<SocketAddr>()
        .map(|s| s.port())
        .or_else(|_| {
            addr.rsplit_once(':')
                .and_then(|(_, port)| port.parse::<u16>().ok())
                .ok_or(())
        })
        .unwrap_or(0)
}

fn initial_statuses(endpoints: &Endpoints, _settings: TlsSettings) -> ListenerStatuses {
    ListenerStatuses {
        https: ListenerSlot::disabled(&endpoints.https_listen),
        redirect_http: ListenerSlot::disabled(format!("0.0.0.0:{REDIRECT_HTTP_PORT}")),
        redirect_https: ListenerSlot::disabled(format!("0.0.0.0:{REDIRECT_HTTPS_PORT}")),
    }
}

impl TlsManager {
    pub fn new(certs_dir: PathBuf, endpoints: Endpoints, settings: TlsSettings) -> Arc<Self> {
        let statuses = initial_statuses(&endpoints, settings);
        Arc::new(Self {
            certs_dir: RwLock::new(certs_dir),
            resolver: Arc::new(CertResolver::default()),
            settings: RwLock::new(settings),
            endpoints: RwLock::new(endpoints),
            app: RwLock::new(None),
            statuses: RwLock::new(statuses),
            tasks: tokio::sync::Mutex::new(ListenerTasks::default()),
        })
    }

    pub fn certs_dir(&self) -> PathBuf {
        self.certs_dir.read().unwrap().clone()
    }

    /// Point the manager at another certificate directory (tests).
    pub fn set_certs_dir(&self, dir: PathBuf) {
        *self.certs_dir.write().unwrap() = dir;
    }

    fn dir(&self) -> PathBuf {
        self.certs_dir.read().unwrap().clone()
    }

    pub fn settings(&self) -> TlsSettings {
        *self.settings.read().unwrap()
    }

    /// Update the listen addresses (called by `main` before serving).
    pub fn set_endpoints(&self, endpoints: Endpoints) {
        *self.endpoints.write().unwrap() = endpoints;
    }

    /// Install the router used by the HTTPS / redirect listeners. Without it
    /// `reconcile` leaves listeners unbound (unit tests drive the router
    /// directly and never open sockets).
    pub fn install_app(&self, app: Router) {
        *self.app.write().unwrap() = Some(app);
    }

    /// Rebuild the resolver identity from the certificate files.
    pub fn reload_cert(&self) -> Result<Option<CertInfo>, String> {
        let dir = self.dir();
        let key = load_active_key(&dir)?;
        self.resolver.set(key);
        load_info(&dir)
    }

    /// Ensure a certificate exists, then load it into the resolver.
    pub fn bootstrap_certs(&self) -> Result<Option<CertInfo>, String> {
        let dir = self.dir();
        ensure_bootstrap(&dir)?;
        self.reload_cert()
    }

    /// Bootstrap only when no certificate has been written yet (read-only
    /// requests on a fresh install).
    pub fn ensure_if_missing(&self) -> Result<Option<CertInfo>, String> {
        let dir = self.dir();
        if load_info(&dir)?.is_none() {
            self.bootstrap_certs()
        } else {
            load_info(&dir)
        }
    }

    /// Periodic maintenance: renew self-signed leaves that are close to
    /// expiry or missing a local address. Imported certificates are left
    /// untouched.
    pub fn maintain(&self) -> Result<Option<CertInfo>, String> {
        let dir = self.dir();
        ensure_bootstrap(&dir)?;
        self.reload_cert()
    }

    /// Persist a new toggle value in memory; callers store it in the settings
    /// table and then call [`Self::reconcile`].
    pub fn set_settings(&self, settings: TlsSettings) {
        *self.settings.write().unwrap() = settings;
    }

    /// Public snapshot for the API.
    pub fn status(&self) -> TlsStatus {
        let settings = self.settings();
        let endpoints = self.endpoints.read().unwrap().clone();
        let listeners = self.statuses.read().unwrap().clone();
        TlsStatus {
            https_enabled: settings.https_enabled,
            redirect_enabled: settings.redirect_enabled,
            http_port: port_of(&endpoints.http_listen),
            https_port: port_of(&endpoints.https_listen),
            http_listen: endpoints.http_listen.clone(),
            https_listen: endpoints.https_listen.clone(),
            listeners,
            certificate: load_info(&self.dir()).ok().flatten(),
        }
    }

    fn server_config(&self) -> Result<Arc<rustls::ServerConfig>, String> {
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| io_err("cannot build TLS config", e))?
            .with_no_client_auth()
            .with_cert_resolver(self.resolver.clone());
        Ok(Arc::new(config))
    }

    /// Bring the HTTPS / redirect listeners in line with the current toggles.
    /// Failed binds are recorded per slot without affecting other listeners.
    pub async fn reconcile(self: &Arc<Self>) {
        let mut tasks = self.tasks.lock().await;
        let settings = self.settings();
        let endpoints = self.endpoints.read().unwrap().clone();
        let app = self.app.read().unwrap().clone();
        let Some(app) = app else {
            return;
        };
        let mut statuses = self.statuses.write().unwrap().clone();

        // HTTPS listener.
        let https_wanted = settings.https_enabled;
        if !https_wanted {
            stop(&mut tasks.https);
            statuses.https = ListenerSlot::disabled(&endpoints.https_listen);
        } else if tasks.https.is_none() {
            if endpoints.https_listen == endpoints.http_listen {
                let message = "HTTPS listen address equals the HTTP listen address";
                statuses.https = ListenerSlot::error(&endpoints.https_listen, message);
                warn!(%message, "https listener disabled");
            } else {
                match self
                    .start_listener(&endpoints.https_listen, app.clone(), true)
                    .await
                {
                    Ok(handle) => {
                        tasks.https = Some(handle);
                        statuses.https = ListenerSlot::running(&endpoints.https_listen);
                    }
                    Err(error) => {
                        warn!(%error, addr = %endpoints.https_listen, "https listener bind failed");
                        statuses.https = ListenerSlot::error(&endpoints.https_listen, error);
                    }
                }
            }
        }

        // Redirect listeners (80 → HTTP port, 443 → HTTPS port). They follow
        // HTTPS: without HTTPS the 443 target does not exist.
        let redirect_wanted = settings.redirect_enabled && settings.https_enabled;
        let http_target = port_of(&endpoints.http_listen);
        let https_target = port_of(&endpoints.https_listen);

        let http_redirect_addr = format!("0.0.0.0:{REDIRECT_HTTP_PORT}");
        if !redirect_wanted {
            stop(&mut tasks.redirect_http);
            statuses.redirect_http = ListenerSlot::disabled(&http_redirect_addr);
        } else if tasks.redirect_http.is_none() {
            let redirect_app = redirect_router("http", http_target);
            match self
                .start_plain_listener(&http_redirect_addr, redirect_app)
                .await
            {
                Ok(handle) => {
                    tasks.redirect_http = Some(handle);
                    statuses.redirect_http = ListenerSlot::running(&http_redirect_addr);
                }
                Err(error) => {
                    warn!(%error, addr = %http_redirect_addr, "redirect listener bind failed");
                    statuses.redirect_http = ListenerSlot::error(&http_redirect_addr, error);
                }
            }
        }

        let https_redirect_addr = format!("0.0.0.0:{REDIRECT_HTTPS_PORT}");
        if !redirect_wanted {
            stop(&mut tasks.redirect_https);
            statuses.redirect_https = ListenerSlot::disabled(&https_redirect_addr);
        } else if tasks.redirect_https.is_none() {
            let redirect_app = redirect_router("https", https_target);
            match self
                .start_listener(&https_redirect_addr, redirect_app, true)
                .await
            {
                Ok(handle) => {
                    tasks.redirect_https = Some(handle);
                    statuses.redirect_https = ListenerSlot::running(&https_redirect_addr);
                }
                Err(error) => {
                    warn!(%error, addr = %https_redirect_addr, "redirect listener bind failed");
                    statuses.redirect_https = ListenerSlot::error(&https_redirect_addr, error);
                }
            }
        }

        *self.statuses.write().unwrap() = statuses;
    }

    async fn start_plain_listener(
        &self,
        addr: &str,
        app: Router,
    ) -> Result<JoinHandle<()>, String> {
        let socket: SocketAddr = addr
            .parse()
            .map_err(|e| format!("invalid listen address {addr}: {e}"))?;
        let listener = TcpListener::bind(socket)
            .await
            .map_err(|e| format!("cannot bind {addr}: {e}"))?;
        info!(%addr, "redirect listener started");
        Ok(tokio::spawn(async move {
            if let Err(error) = axum::serve(listener, app).await {
                warn!(%error, "redirect listener stopped");
            }
        }))
    }

    async fn start_listener(
        &self,
        addr: &str,
        app: Router,
        tls: bool,
    ) -> Result<JoinHandle<()>, String> {
        let socket: SocketAddr = addr
            .parse()
            .map_err(|e| format!("invalid listen address {addr}: {e}"))?;
        let listener = TcpListener::bind(socket)
            .await
            .map_err(|e| format!("cannot bind {addr}: {e}"))?;
        let handle = if tls {
            let config = self.server_config()?;
            let acceptor = tokio_rustls::TlsAcceptor::from(config);
            let tls_listener = TlsListener {
                inner: listener,
                acceptor,
            };
            info!(%addr, "TLS listener started");
            tokio::spawn(async move {
                if let Err(error) = axum::serve(tls_listener, app).await {
                    warn!(%error, "TLS listener stopped");
                }
            })
        } else {
            info!(%addr, "listener started");
            tokio::spawn(async move {
                if let Err(error) = axum::serve(listener, app).await {
                    warn!(%error, "listener stopped");
                }
            })
        };
        Ok(handle)
    }
}

fn stop(handle: &mut Option<JoinHandle<()>>) {
    if let Some(task) = handle.take() {
        task.abort();
    }
}

/// Spawn the periodic certificate maintenance task (renewal and SAN checks).
pub fn spawn_cert_maintenance(state: crate::state::AppState) {
    tokio::spawn(async move {
        let mut interval =
            tokio::time::interval(Duration::from_secs(MAINTENANCE_INTERVAL_HOURS * 3600));
        // The first tick completes immediately; startup already bootstrapped.
        interval.tick().await;
        loop {
            interval.tick().await;
            let tls = state.tls.clone();
            match tokio::task::spawn_blocking(move || tls.maintain()).await {
                Ok(Ok(Some(info))) => {
                    info!(source = %info.source, expires_at = info.expires_at, days_left = info.days_left, "tls certificate checked");
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => warn!(%error, "tls certificate maintenance failed"),
                Err(error) => warn!(%error, "tls certificate maintenance task failed"),
            }
        }
    });
}

/* ── TLS listener adapter for axum ───────────────────────────────────────── */

/// `axum::serve` listener that performs the TLS handshake per connection.
pub struct TlsListener {
    inner: TcpListener,
    acceptor: tokio_rustls::TlsAcceptor,
}

impl axum::serve::Listener for TlsListener {
    type Io = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.inner.accept().await {
                Ok((stream, addr)) => match self.acceptor.accept(stream).await {
                    Ok(tls) => return (tls, addr),
                    Err(error) => {
                        tracing::debug!(%error, "TLS handshake failed");
                        continue;
                    }
                },
                Err(error) => {
                    tracing::warn!(%error, "TCP accept failed");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/* ── 80/443 redirect ─────────────────────────────────────────────────────── */

#[derive(Clone)]
struct RedirectTarget {
    scheme: &'static str,
    port: u16,
}

fn redirect_router(scheme: &'static str, port: u16) -> Router {
    Router::new()
        .fallback(redirect_handler)
        .layer(Extension(RedirectTarget { scheme, port }))
}

/// Strip any `:port` suffix from a Host header, keeping IPv6 brackets.
fn strip_port(host: &str) -> &str {
    if host.starts_with('[') {
        if let Some(end) = host.find(']') {
            return &host[..=end];
        }
        return host;
    }
    if let Some(index) = host.rfind(':')
        && host[index + 1..].bytes().all(|b| b.is_ascii_digit())
    {
        return &host[..index];
    }
    host
}

async fn redirect_handler(
    Extension(target): Extension<RedirectTarget>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty())
        .unwrap_or("localhost");
    let host = strip_port(host.trim());
    let path = uri.path_and_query().map(|pq| pq.as_str()).unwrap_or("/");
    let location = format!("{}://{host}:{}{path}", target.scheme, target.port);
    (
        StatusCode::MOVED_PERMANENTLY,
        [(header::LOCATION, location)],
    )
        .into_response()
}

/// `GET/PUT /api/v1/network/tls` handler body shared with the router module.
pub async fn tls_status(State(state): State<crate::state::AppState>) -> TlsStatus {
    state.tls.status()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_creates_ca_and_leaf_with_expected_fields() {
        let dir = tempfile::tempdir().unwrap();
        ensure_bootstrap(dir.path()).unwrap();
        let info = load_info(dir.path()).unwrap().unwrap();
        assert_eq!(info.source, "self_signed");
        assert!(info.auto_renew);
        assert!(info.dns_names.contains(&"localhost".to_string()));
        assert!(info.ip_addresses.contains(&"127.0.0.1".to_string()));
        assert!(info.ip_addresses.contains(&"::1".to_string()));
        assert!(info.expires_at > now_unix() + 700 * 86_400);
        assert!(info.days_left > 700);
        assert!(info.ca_fingerprint.is_some());
        assert!(dir.path().join(CA_KEY).exists());
        assert!(dir.path().join(SERVER_KEY).exists());
    }

    #[test]
    fn bootstrap_is_idempotent_and_keeps_ca() {
        let dir = tempfile::tempdir().unwrap();
        ensure_bootstrap(dir.path()).unwrap();
        let first = load_info(dir.path()).unwrap().unwrap();
        let first_leaf = std::fs::read_to_string(dir.path().join(SERVER_CERT)).unwrap();
        ensure_bootstrap(dir.path()).unwrap();
        let second = load_info(dir.path()).unwrap().unwrap();
        let second_leaf = std::fs::read_to_string(dir.path().join(SERVER_CERT)).unwrap();
        assert_eq!(first.ca_fingerprint, second.ca_fingerprint);
        assert_eq!(
            first_leaf, second_leaf,
            "healthy leaf must not be re-issued"
        );
    }

    #[test]
    fn regenerate_reissues_leaf_but_keeps_ca_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        ensure_bootstrap(dir.path()).unwrap();
        let before = load_info(dir.path()).unwrap().unwrap();
        let leaf_before = std::fs::read_to_string(dir.path().join(SERVER_CERT)).unwrap();
        let after = use_self_signed(dir.path(), true).unwrap();
        let leaf_after = std::fs::read_to_string(dir.path().join(SERVER_CERT)).unwrap();
        assert_eq!(before.ca_fingerprint, after.ca_fingerprint);
        assert_ne!(leaf_before, leaf_after);
        assert_eq!(after.source, "self_signed");
    }

    #[test]
    fn missing_san_entry_triggers_reissue() {
        let dir = tempfile::tempdir().unwrap();
        ensure_bootstrap(dir.path()).unwrap();
        let before = std::fs::read_to_string(dir.path().join(SERVER_CERT)).unwrap();
        let mut wanted = desired_sans();
        wanted.push("nas.example.lan".to_string());
        let reissued = refresh_self_signed_leaf(dir.path(), &wanted).unwrap();
        assert!(reissued);
        let info = load_info(dir.path()).unwrap().unwrap();
        assert!(info.dns_names.contains(&"nas.example.lan".to_string()));
        let after = std::fs::read_to_string(dir.path().join(SERVER_CERT)).unwrap();
        assert_ne!(before, after);
        // Once present, the same SAN set is stable.
        assert!(!refresh_self_signed_leaf(dir.path(), &wanted).unwrap());
    }

    #[test]
    fn imported_certificate_wins_and_is_not_modified() {
        let dir = tempfile::tempdir().unwrap();
        // Build an external self-signed cert/key with rcgen.
        let mut params = CertificateParams::new(vec!["nas.example.com".to_string()]).unwrap();
        params
            .distinguished_name
            .push(DnType::CommonName, "nas.example.com");
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let cert = params.self_signed(&key).unwrap();
        let info = import_cert(dir.path(), &cert.pem(), &key.serialize_pem()).unwrap();
        assert_eq!(info.source, "imported");
        assert!(!info.auto_renew);
        assert_eq!(info.domain, "nas.example.com");
        let saved = std::fs::read_to_string(dir.path().join(IMPORTED_CERT)).unwrap();
        // ensure_bootstrap must leave imported files alone.
        ensure_bootstrap(dir.path()).unwrap();
        assert_eq!(
            saved,
            std::fs::read_to_string(dir.path().join(IMPORTED_CERT)).unwrap()
        );
        let active = load_info(dir.path()).unwrap().unwrap();
        assert_eq!(active.source, "imported");
        // Switching back restores the self-signed leaf.
        let restored = use_self_signed(dir.path(), false).unwrap();
        assert_eq!(restored.source, "self_signed");
        assert!(!dir.path().join(IMPORTED_CERT).exists());
    }

    #[test]
    fn import_rejects_mismatched_key() {
        let dir = tempfile::tempdir().unwrap();
        let mut params = CertificateParams::new(vec!["a.example.com".to_string()]).unwrap();
        params
            .distinguished_name
            .push(DnType::CommonName, "a.example.com");
        let key_a = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let cert_a = params.self_signed(&key_a).unwrap();
        let key_b = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let error = import_cert(dir.path(), &cert_a.pem(), &key_b.serialize_pem()).unwrap_err();
        assert!(error.contains("not usable together"), "unexpected: {error}");
        assert!(!dir.path().join(IMPORTED_KEY).exists());
    }

    #[test]
    fn import_rejects_garbage() {
        let dir = tempfile::tempdir().unwrap();
        assert!(import_cert(dir.path(), "not a cert", "not a key").is_err());
    }

    #[test]
    fn resolver_serves_loaded_certificate() {
        let dir = tempfile::tempdir().unwrap();
        ensure_bootstrap(dir.path()).unwrap();
        let key = load_active_key(dir.path()).unwrap().unwrap();
        let resolver = CertResolver::default();
        resolver.set(Some(key));
        assert!(resolver.current.read().unwrap().is_some());
        resolver.set(None);
        assert!(resolver.current.read().unwrap().is_none());
    }

    #[test]
    fn redirect_location_uses_host_and_target_port() {
        assert_eq!(strip_port("nas.local:80"), "nas.local");
        assert_eq!(strip_port("nas.local"), "nas.local");
        assert_eq!(strip_port("[fe80::1]:8080"), "[fe80::1]");
        assert_eq!(strip_port("[fe80::1]"), "[fe80::1]");
    }

    #[test]
    fn status_reports_configured_endpoints() {
        let dir = tempfile::tempdir().unwrap();
        let manager = TlsManager::new(
            dir.path().to_path_buf(),
            Endpoints {
                http_listen: "0.0.0.0:8088".into(),
                https_listen: "0.0.0.0:8443".into(),
            },
            TlsSettings::default(),
        );
        let status = manager.status();
        assert_eq!(status.http_port, 8088);
        assert_eq!(status.https_port, 8443);
        assert!(status.https_enabled);
        assert!(!status.redirect_enabled);
        assert_eq!(status.listeners.https.state, "disabled");
    }

    #[tokio::test]
    async fn redirect_router_preserves_host_path_and_query() {
        use axum::body::Body;
        use axum::http::Request;
        use tower::ServiceExt;

        let request = Request::builder()
            .uri("/app/settings/network?tab=tls")
            .header(header::HOST, "192.168.1.10:80")
            .body(Body::empty())
            .unwrap();
        let response = redirect_router("https", 8443)
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(
            response.headers().get(header::LOCATION).unwrap(),
            "https://192.168.1.10:8443/app/settings/network?tab=tls"
        );

        // IPv6 Host keeps its brackets and drops the port.
        let request = Request::builder()
            .uri("/")
            .header(header::HOST, "[fe80::1]:80")
            .body(Body::empty())
            .unwrap();
        let response = redirect_router("http", 8088)
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::MOVED_PERMANENTLY);
        assert_eq!(
            response.headers().get(header::LOCATION).unwrap(),
            "http://[fe80::1]:8088/"
        );
    }

    #[tokio::test]
    async fn tls_listener_completes_handshake_trusted_by_device_ca() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = tempfile::tempdir().unwrap();
        let manager = TlsManager::new(
            dir.path().to_path_buf(),
            Endpoints::default(),
            TlsSettings::default(),
        );
        manager.bootstrap_certs().unwrap();
        let server_config = manager.server_config().unwrap();

        let app = Router::new().route("/ping", axum::routing::get(|| async { "pong" }));
        let inner = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = inner.local_addr().unwrap();
        let listener = TlsListener {
            inner,
            acceptor: tokio_rustls::TlsAcceptor::from(server_config),
        };
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // The client trusts only the device CA: the self-signed leaf alone
        // would be rejected, so a successful request proves CA issuance.
        let ca_pem = ca_pem(dir.path()).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        for cert in rustls_pemfile::certs(&mut ca_pem.as_bytes()) {
            roots.add(cert.unwrap()).unwrap();
        }
        let client_config = rustls::ClientConfig::builder_with_provider(Arc::new(provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client_config));
        let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let server_name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let mut tls = connector.connect(server_name, stream).await.unwrap();
        tls.write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut response = Vec::new();
        tls.read_to_end(&mut response).await.unwrap();
        let text = String::from_utf8_lossy(&response);
        assert!(
            text.starts_with("HTTP/1.1 200"),
            "unexpected response: {text}"
        );
        assert!(text.ends_with("pong"), "unexpected response: {text}");
        task.abort();
    }
}
