//! Server-side WebAuthn (passkey) verification for `docs/api.md`, "Passkey".
//!
//! Pure Rust only: signature checks run through `ring` (already in the tree
//! via rustls), CBOR ceremony structures decode with `ciborium`. No OpenSSL,
//! so zigbuild cross-compiles the Linux target unchanged.
//!
//! Challenges are one-time, expire after five minutes and live in an
//! in-memory map: a process restart drops pending challenges, which only
//! means an in-flight registration or login has to be restarted.

use axum::http::HeaderMap;
use base64::Engine;
use ciborium::Value as CborValue;
use ring::digest;
use ring::rand::SecureRandom;
use ring::signature;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;

/// Challenges expire after this many seconds (`docs/api.md`).
pub const CHALLENGE_TTL_SECS: u64 = 300;
/// Passkeys are enabled by default. Setting this variable to anything other
/// than `0`/`false`/empty disables all passkey endpoints, which then answer
/// `PASSKEY_NOT_SUPPORTED`.
pub const DISABLED_ENV: &str = "NASTRA_PASSKEYS_DISABLED";
/// Optional deployment overrides for the relying party id and allowed
/// origins; defaults are derived from the request `Host` header.
pub const RP_ID_ENV: &str = "NASTRA_PASSKEY_RP_ID";
pub const ORIGINS_ENV: &str = "NASTRA_PASSKEY_ORIGINS";

/// Whether this host serves WebAuthn at all: enabled by default, disabled
/// only when the variable is set to a truthy value (`true`, `1`, ...).
pub fn supported() -> bool {
    match std::env::var(DISABLED_ENV) {
        Ok(value) => !matches!(value.as_str(), "" | "0" | "false"),
        Err(_) => true,
    }
}

pub fn b64url_encode(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn b64url_decode(value: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(value)
        .ok()
}

/// The relying party identity for one request: the rp id and the origins
/// accepted in `clientDataJSON`.
#[derive(Debug, Clone)]
pub struct OriginContext {
    pub rp_id: String,
    pub origins: Vec<String>,
}

/// Derive the relying party id and allowed origins. Deployments that need a
/// fixed identity set `NASTRA_PASSKEY_RP_ID` and `NASTRA_PASSKEY_ORIGINS`
/// (comma-separated); otherwise the request `Host` header decides, so the
/// panel works on any address or hostname without configuration.
pub fn origin_context(headers: &HeaderMap) -> OriginContext {
    let configured_rp = std::env::var(RP_ID_ENV).unwrap_or_default();
    let configured_origins = std::env::var(ORIGINS_ENV).unwrap_or_default();
    if !configured_rp.trim().is_empty() || !configured_origins.trim().is_empty() {
        let host = headers
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("localhost")
            .to_string();
        let rp_id = if configured_rp.trim().is_empty() {
            host.split(':').next().unwrap_or("localhost").to_string()
        } else {
            configured_rp.trim().to_string()
        };
        let mut origins: Vec<String> = configured_origins
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if origins.is_empty() {
            origins = vec![format!("http://{host}"), format!("https://{host}")];
        }
        return OriginContext { rp_id, origins };
    }
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost")
        .to_string();
    OriginContext {
        rp_id: host.split(':').next().unwrap_or("localhost").to_string(),
        origins: vec![format!("http://{host}"), format!("https://{host}")],
    }
}

/// What a pending challenge was created for.
#[derive(Debug, Clone)]
pub enum ChallengeKind {
    /// Registration by an already signed-in user.
    Register { username: String },
    /// Login on the login page, no session required.
    Authenticate,
}

#[derive(Debug, Clone)]
pub struct PendingChallenge {
    pub kind: ChallengeKind,
    pub challenge: Vec<u8>,
    pub rp_id: String,
    pub origins: Vec<String>,
    pub expires_at: u64,
}

/// One-time challenges, held in memory and swept on insert.
#[derive(Debug, Default)]
pub struct ChallengeStore {
    entries: Mutex<HashMap<String, PendingChallenge>>,
}

impl ChallengeStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Store a fresh challenge (32 random bytes); returns its id and the
    /// challenge bytes (the options JSON needs them, `take` consumes them).
    pub fn insert(&self, kind: ChallengeKind, ctx: &OriginContext, now: u64) -> (String, Vec<u8>) {
        let mut random = [0u8; 32];
        ring::rand::SystemRandom::new()
            .fill(&mut random)
            .expect("system random source is available");
        let id = uuid::Uuid::new_v4().simple().to_string();
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|_, entry| entry.expires_at > now);
        entries.insert(
            id.clone(),
            PendingChallenge {
                kind,
                challenge: random.to_vec(),
                rp_id: ctx.rp_id.clone(),
                origins: ctx.origins.clone(),
                expires_at: now + CHALLENGE_TTL_SECS,
            },
        );
        (id, random.to_vec())
    }

    /// Consume a challenge by id. Returns `None` when unknown, already used
    /// or expired — every case maps to `INVALID_REQUEST`.
    pub fn take(&self, id: &str, now: u64) -> Option<PendingChallenge> {
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|_, entry| entry.expires_at > now);
        entries.remove(id).filter(|entry| entry.expires_at > now)
    }
}

/// A credential descriptor in the WebAuthn JSON mapping.
pub struct CredentialDescriptor {
    pub id: String,
}

/// `PublicKeyCredentialCreationOptions` as JSON (`docs/api.md`: binary
/// fields base64url; shape per `web/packages/api/src/webauthn.ts`).
pub fn creation_options(
    ctx: &OriginContext,
    challenge: &[u8],
    username: &str,
    user_id: &[u8],
    exclude: &[CredentialDescriptor],
) -> Value {
    let exclude: Vec<Value> = exclude
        .iter()
        .map(|descriptor| json!({ "id": descriptor.id, "type": "public-key" }))
        .collect();
    json!({
        "challenge": b64url_encode(challenge),
        "rp": { "name": "Nastra", "id": ctx.rp_id },
        "user": {
            "id": b64url_encode(user_id),
            "name": username,
            "displayName": username,
        },
        "pubKeyCredParams": [
            { "type": "public-key", "alg": -7 },
            { "type": "public-key", "alg": -257 },
        ],
        "timeout": 60_000,
        "excludeCredentials": exclude,
        "authenticatorSelection": {
            "residentKey": "preferred",
            "userVerification": "preferred",
        },
        "attestation": "none",
    })
}

/// `PublicKeyCredentialRequestOptions` as JSON.
pub fn request_options(
    ctx: &OriginContext,
    challenge: &[u8],
    allow: &[CredentialDescriptor],
) -> Value {
    let allow: Vec<Value> = allow
        .iter()
        .map(|descriptor| json!({ "id": descriptor.id, "type": "public-key" }))
        .collect();
    json!({
        "challenge": b64url_encode(challenge),
        "rpId": ctx.rp_id,
        "timeout": 60_000,
        "allowCredentials": allow,
        "userVerification": "preferred",
    })
}

/// `response` of a browser `navigator.credentials.create()` result.
#[derive(Debug, Clone, Deserialize)]
pub struct AttestationResponse {
    #[serde(rename = "clientDataJSON")]
    pub client_data_json: String,
    #[serde(rename = "attestationObject")]
    pub attestation_object: String,
}

/// The serialized `PublicKeyCredential` from registration.
#[derive(Debug, Clone, Deserialize)]
pub struct RegistrationCredential {
    pub id: String,
    #[serde(rename = "rawId")]
    pub raw_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub response: AttestationResponse,
}

/// `response` of a browser `navigator.credentials.get()` result.
#[derive(Debug, Clone, Deserialize)]
pub struct AssertionResponse {
    #[serde(rename = "clientDataJSON")]
    pub client_data_json: String,
    #[serde(rename = "authenticatorData")]
    pub authenticator_data: String,
    pub signature: String,
    #[serde(rename = "userHandle", default)]
    pub user_handle: Option<String>,
}

/// The serialized `PublicKeyCredential` from authentication.
#[derive(Debug, Clone, Deserialize)]
pub struct AuthenticationCredential {
    pub id: String,
    #[serde(rename = "rawId")]
    pub raw_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub response: AssertionResponse,
}

/// The verified parts of `clientDataJSON`.
#[derive(Debug, Deserialize)]
struct ClientData {
    #[serde(rename = "type")]
    kind: String,
    challenge: String,
    origin: String,
    #[serde(rename = "crossOrigin", default)]
    cross_origin: Option<bool>,
}

/// Parsed `authenticatorData` with the checks that do not need the credential.
struct AuthData {
    sign_count: u32,
    /// The raw COSE public key bytes appended after the fixed header.
    public_key: Vec<u8>,
}

fn parse_auth_data(bytes: &[u8], ctx: &OriginContext) -> Option<AuthData> {
    if bytes.len() < 38 {
        // rpIdHash(32) + flags(1) + counter(4), plus at least one COSE byte.
        return None;
    }
    let rp_hash = digest::digest(&digest::SHA256, ctx.rp_id.as_bytes());
    if bytes[..32] != *rp_hash.as_ref() {
        return None;
    }
    let flags = bytes[32];
    if flags & 0x01 == 0 {
        // User presence is mandatory.
        return None;
    }
    let sign_count = u32::from_be_bytes([bytes[33], bytes[34], bytes[35], bytes[36]]);
    Some(AuthData {
        sign_count,
        public_key: bytes[37..].to_vec(),
    })
}

/// Validate `clientDataJSON` against the ceremony expectations.
fn check_client_data(
    client_data_json: &[u8],
    expected_type: &str,
    challenge: &[u8],
    ctx: &OriginContext,
) -> Option<()> {
    let data: ClientData = serde_json::from_slice(client_data_json).ok()?;
    if data.kind != expected_type {
        return None;
    }
    if data.challenge != b64url_encode(challenge) {
        return None;
    }
    if !ctx.origins.iter().any(|origin| origin == &data.origin) {
        return None;
    }
    if data.cross_origin == Some(true) {
        return None;
    }
    Some(())
}

/// A COSE public key reduced to something `ring` can verify with.
enum VerifyingKey {
    /// ES256: raw P-256 coordinates.
    EcdsaP256 { x: [u8; 32], y: [u8; 32] },
    /// RS256: modulus and exponent.
    RsaPkcs1 { modulus: Vec<u8>, exponent: Vec<u8> },
}

fn parse_cose_public_key(cose: &[u8]) -> Option<(i64, VerifyingKey)> {
    let value: CborValue = ciborium::from_reader(cose).ok()?;
    let CborValue::Map(map) = value else {
        return None;
    };
    let int = |value: &CborValue| -> Option<i64> {
        match value {
            CborValue::Integer(n) => i64::try_from(*n).ok(),
            _ => None,
        }
    };
    fn bytes(value: &CborValue) -> Option<&[u8]> {
        match value {
            CborValue::Bytes(b) => Some(b),
            _ => None,
        }
    }
    let get = |key: i64| {
        map.iter()
            .find(|(k, _)| int(k) == Some(key))
            .map(|(_, v)| v)
    };
    let kty = int(get(1)?)?;
    match kty {
        // EC2 with P-256.
        2 => {
            let crv = int(get(-1)?)?;
            if crv != -7 {
                return None;
            }
            let x = bytes(get(-2)?)?;
            let y = bytes(get(-3)?)?;
            if x.len() != 32 || y.len() != 32 {
                return None;
            }
            let mut x_arr = [0u8; 32];
            let mut y_arr = [0u8; 32];
            x_arr.copy_from_slice(x);
            y_arr.copy_from_slice(y);
            Some((-7, VerifyingKey::EcdsaP256 { x: x_arr, y: y_arr }))
        }
        // RSA.
        3 => {
            let n = bytes(get(-1)?)?.to_vec();
            let e = bytes(get(-2)?)?.to_vec();
            if n.is_empty() || e.is_empty() {
                return None;
            }
            Some((
                -257,
                VerifyingKey::RsaPkcs1 {
                    modulus: n,
                    exponent: e,
                },
            ))
        }
        _ => None,
    }
}

fn der_length(len: usize) -> Vec<u8> {
    if len < 0x80 {
        vec![len as u8]
    } else if len < 0x100 {
        vec![0x81, len as u8]
    } else {
        vec![0x82, (len >> 8) as u8, (len & 0xff) as u8]
    }
}

fn der_integer(bytes: &[u8]) -> Vec<u8> {
    let mut content = bytes.to_vec();
    if content[0] & 0x80 != 0 {
        content.insert(0, 0x00);
    }
    let mut out = vec![0x02];
    out.extend(der_length(content.len()));
    out.extend(content);
    out
}

/// SubjectPublicKeyInfo DER for an RSA key.
fn rsa_spki(modulus: &[u8], exponent: &[u8]) -> Vec<u8> {
    let algorithm = vec![
        0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b, 0x05, 0x00,
    ];
    let n = der_integer(modulus);
    let e = der_integer(exponent);
    // BIT STRING wrapper: one unused-bits byte followed by the DER key.
    let mut bit_string_content = vec![0x00];
    bit_string_content.extend(&n);
    bit_string_content.extend(&e);
    let mut bit_string = vec![0x03];
    bit_string.extend(der_length(bit_string_content.len()));
    bit_string.extend(bit_string_content);

    let mut algorithm_sequence = vec![0x30];
    algorithm_sequence.extend(der_length(algorithm.len()));
    algorithm_sequence.extend(&algorithm);

    let mut content = algorithm_sequence;
    content.extend(&bit_string);
    let mut out = vec![0x30];
    out.extend(der_length(content.len()));
    out.extend(content);
    out
}

/// Verify a signature over `base` with the parsed COSE key.
fn verify_signature(key: &VerifyingKey, base: &[u8], sig: &[u8]) -> bool {
    match key {
        VerifyingKey::EcdsaP256 { x, y } => {
            // ring verifies ECDSA against the uncompressed SEC1 point
            // (0x04 || x || y); WebAuthn ES256 signatures are ASN.1 DER.
            let mut point = Vec::with_capacity(65);
            point.push(0x04);
            point.extend_from_slice(x);
            point.extend_from_slice(y);
            signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, point)
                .verify(base, sig)
                .is_ok()
        }
        VerifyingKey::RsaPkcs1 { modulus, exponent } => {
            let algorithm = &signature::RSA_PKCS1_2048_8192_SHA256;
            let spki = rsa_spki(modulus, exponent);
            signature::UnparsedPublicKey::new(algorithm, &spki)
                .verify(base, sig)
                .is_ok()
        }
    }
}

/// The outcome of a successful registration verification.
pub struct VerifiedRegistration {
    /// base64url of `rawId` — the credential id.
    pub credential_id: String,
    /// Raw COSE public key bytes, stored for later assertions.
    pub public_key: Vec<u8>,
    pub sign_count: u32,
}

/// Verify a registration ceremony. Every failure collapses to `None`; the
/// router maps it to `PASSKEY_VERIFICATION_FAILED` without distinguishing
/// the reason (`docs/api.md`: prevent enumeration).
pub fn verify_registration(
    credential: &RegistrationCredential,
    challenge: &[u8],
    ctx: &OriginContext,
) -> Option<VerifiedRegistration> {
    if credential.kind != "public-key" {
        return None;
    }
    let client_data_json = b64url_decode(&credential.response.client_data_json)?;
    check_client_data(&client_data_json, "webauthn.create", challenge, ctx)?;
    let attestation_object = b64url_decode(&credential.response.attestation_object)?;

    // attestationObject: CBOR map { fmt, authData, attestation, ... }.
    let object: CborValue = ciborium::from_reader(attestation_object.as_slice()).ok()?;
    let CborValue::Map(map) = object else {
        return None;
    };
    let field = |name: &str| {
        map.iter()
            .find(|(k, _)| matches!(k, CborValue::Text(t) if t.as_str() == name))
            .map(|(_, v)| v)
    };
    let fmt = field("fmt")?;
    let CborValue::Text(fmt) = fmt else {
        return None;
    };
    if fmt != "none" && fmt != "packed" {
        return None;
    }
    let auth_data = field("authData")?;
    let CborValue::Bytes(auth_data) = auth_data else {
        return None;
    };
    let auth = parse_auth_data(auth_data, ctx)?;

    // Packed self-attestation carries a signature over authData ||
    // sha256(clientDataJSON); "none" carries none. When an x5c chain is
    // present the signature is still checked against the embedded credential
    // key, which is the same key in every ceremony this panel accepts.
    if fmt == "packed" {
        let attestation = field("attestation")?;
        let CborValue::Map(attestation_map) = attestation else {
            return None;
        };
        let sig = attestation_map
            .iter()
            .find(|(k, _)| matches!(k, CborValue::Integer(n) if i128::from(*n) == 2))
            .map(|(_, v)| v)?;
        let CborValue::Bytes(sig) = sig else {
            return None;
        };
        let mut base = auth_data.clone();
        base.extend(digest::digest(&digest::SHA256, &client_data_json).as_ref());
        let (_, key) = parse_cose_public_key(&auth.public_key)?;
        if !verify_signature(&key, &base, sig) {
            return None;
        }
    }

    // The credential key itself must be one we can verify assertions with.
    parse_cose_public_key(&auth.public_key)?;
    Some(VerifiedRegistration {
        credential_id: credential.raw_id.clone(),
        public_key: auth.public_key,
        sign_count: auth.sign_count,
    })
}

/// Verify an assertion ceremony against the stored credential. Returns the
/// new signature counter, or `None` on any failure (including a counter
/// regression, which suggests a cloned authenticator).
pub fn verify_assertion(
    credential: &AuthenticationCredential,
    stored_public_key: &[u8],
    stored_sign_count: u32,
    challenge: &[u8],
    ctx: &OriginContext,
) -> Option<u32> {
    if credential.kind != "public-key" {
        return None;
    }
    let client_data_json = b64url_decode(&credential.response.client_data_json)?;
    check_client_data(&client_data_json, "webauthn.get", challenge, ctx)?;
    let auth_data = b64url_decode(&credential.response.authenticator_data)?;
    let signature = b64url_decode(&credential.response.signature)?;
    let auth = parse_auth_data(&auth_data, ctx)?;

    // Clone detection: a counter that moves backwards after having been
    // used means two authenticators share one credential.
    if auth.sign_count != 0 && auth.sign_count < stored_sign_count {
        return None;
    }

    let mut base = auth_data.clone();
    base.extend(digest::digest(&digest::SHA256, &client_data_json).as_ref());
    let (_, key) = parse_cose_public_key(stored_public_key)?;
    if !verify_signature(&key, &base, &signature) {
        return None;
    }
    Some(auth.sign_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_store_is_one_time_and_expiring() {
        let store = ChallengeStore::new();
        let ctx = OriginContext {
            rp_id: "localhost".into(),
            origins: vec!["http://localhost".into()],
        };
        let (id, challenge) = store.insert(ChallengeKind::Authenticate, &ctx, 1000);
        assert_eq!(challenge.len(), 32);
        assert!(store.take(&id, 1000).is_some());
        // One-time: the second take fails.
        assert!(store.take(&id, 1000).is_none());
        // Expiry: five minutes after creation.
        let (id2, _) = store.insert(ChallengeKind::Authenticate, &ctx, 1000);
        assert!(store.take(&id2, 1000 + CHALLENGE_TTL_SECS).is_none());
    }
}
