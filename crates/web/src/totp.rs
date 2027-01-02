//! TOTP (RFC 6238) and backup codes for two-factor authentication
//! (`docs/api.md`, "2FA"). Pure Rust only: HMAC-SHA1 through `ring` (already
//! in the dependency tree via rustls), a hand-rolled RFC 4648 base32 codec,
//! and constant-time comparisons.

use base64::Engine;
use ring::digest::{self, SHA256};
use ring::hmac;
use ring::rand::SecureRandom;
use serde::Serialize;

/// TOTP step length in seconds (`docs/api.md`: 6-digit codes, 30s window).
pub const TOTP_PERIOD_SECS: u64 = 30;
/// Number of backup codes issued per enrolment.
pub const BACKUP_CODE_COUNT: usize = 10;

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Constant-time slice comparison (ring's deprecated helper removed).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

/// RFC 4648 base32 encoding (no padding).
pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for &byte in data {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32_ALPHABET[((buffer >> bits) & 0x1f) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32_ALPHABET[((buffer << (5 - bits)) & 0x1f) as usize] as char);
    }
    out
}

/// RFC 4648 base32 decoding. Returns `None` on invalid characters.
pub fn base32_decode(encoded: &str) -> Option<Vec<u8>> {
    let mut buffer = 0u32;
    let mut bits = 0u32;
    let mut out = Vec::new();
    for ch in encoded.bytes() {
        let value = match ch {
            b'A'..=b'Z' => ch - b'A',
            b'a'..=b'z' => ch - b'a',
            b'2'..=b'7' => ch - b'2' + 26,
            b'=' => continue,
            _ => return None,
        };
        buffer = (buffer << 5) | u32::from(value);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

/// A fresh 160-bit secret, base32-encoded (no padding).
pub fn generate_secret() -> String {
    let mut bytes = [0u8; 20];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .expect("system random source is available");
    base32_encode(&bytes)
}

/// The `otpauth://` URI the client turns into a QR code locally
/// (`docs/api.md`: the URI never leaves the client for a third party).
pub fn otpauth_uri(username: &str, secret: &str) -> String {
    format!(
        "otpauth://totp/Nastra%3A{username}?secret={secret}&issuer=Nastra&algorithm=SHA1&digits=6&period={TOTP_PERIOD_SECS}"
    )
}

/// The 6-digit code for `time_secs` under `secret` (base32).
pub fn totp_code(secret: &str, time_secs: u64) -> Option<String> {
    let key_bytes = base32_decode(secret)?;
    if key_bytes.is_empty() {
        return None;
    }
    let counter = time_secs / TOTP_PERIOD_SECS;
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &key_bytes);
    let mut message = [0u8; 8];
    for (i, byte) in counter.to_be_bytes().iter().enumerate() {
        message[i] = *byte;
    }
    let tag = hmac::sign(&key, &message);
    let hash = tag.as_ref();
    // Dynamic truncation (RFC 4238 / 6238).
    let offset = usize::from(hash[19] & 0x0f);
    // RFC 4238 §5.3: clear the top bit, then reduce modulo 10^6 digits.
    let value = (u32::from_be_bytes([
        hash[offset],
        hash[offset + 1],
        hash[offset + 2],
        hash[offset + 3],
    ]) & 0x7fff_ffff)
        % 1_000_000;
    Some(format!("{value:06}"))
}

/// Verify a 6-digit TOTP code, allowing one step (±30 s) of clock drift in
/// both directions, compared in constant time.
pub fn verify_totp(secret: &str, code: &str, now_secs: u64) -> bool {
    let step = now_secs / TOTP_PERIOD_SECS;
    for drift in [0i64, 1, -1] {
        let counter = match i64::try_from(step) {
            Ok(value) => value.checked_add(drift),
            Err(_) => None,
        };
        let Ok(counter) = u64::try_from(counter.unwrap_or(i64::MAX)) else {
            continue;
        };
        let Some(expected) = totp_code(secret, counter * TOTP_PERIOD_SECS) else {
            continue;
        };
        if constant_time_eq(expected.as_bytes(), code.as_bytes()) {
            return true;
        }
    }
    false
}

/// SHA-256 digest of a normalized backup code; only the digest is stored.
pub fn hash_backup_code(code: &str) -> String {
    let normalized = normalize_backup_code(code);
    let mut hasher = digest::Context::new(&SHA256);
    hasher.update(normalized.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hasher.finish())
}

/// A backup code as typed by the user: uppercase, dashes and spaces removed.
pub fn normalize_backup_code(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .flat_map(|c| c.to_uppercase())
        .collect()
}

/// One freshly issued backup code batch: the plaintext (shown once) and the
/// digests to store.
pub struct BackupCodes {
    pub plaintext: Vec<String>,
    pub hashes: Vec<String>,
}

/// Generate `BACKUP_CODE_COUNT` single-use backup codes, displayed as
/// `xxxxx-xxxxx` over an unambiguous alphabet.
pub fn generate_backup_codes() -> BackupCodes {
    const ALPHABET: &[u8; 31] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut random = [0u8; BACKUP_CODE_COUNT * 10];
    ring::rand::SystemRandom::new()
        .fill(&mut random)
        .expect("system random source is available");
    let mut plaintext = Vec::with_capacity(BACKUP_CODE_COUNT);
    let mut hashes = Vec::with_capacity(BACKUP_CODE_COUNT);
    for chunk in random.as_chunks::<10>().0 {
        let chars: String = chunk
            .iter()
            .map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char)
            .collect();
        let display = format!("{}-{}", &chars[..5], &chars[5..]);
        hashes.push(hash_backup_code(&display));
        plaintext.push(display);
    }
    BackupCodes { plaintext, hashes }
}

/// The `GET /api/v1/auth/2fa` body (`web/packages/api/src/types.ts`).
#[derive(Debug, Clone, Serialize)]
pub struct TwoFactorStatus {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_codes_left: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base32_roundtrips() {
        assert_eq!(base32_encode(b""), "");
        assert_eq!(base32_encode(b"f"), "MY");
        assert_eq!(base32_encode(b"foo"), "MZXW6");
        assert_eq!(base32_encode(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32_decode("MZXW6YTBOI").unwrap(), b"foobar".to_vec());
        // Lowercase input and padding-free decoding both work.
        assert_eq!(base32_decode("mfrggzdf").unwrap(), b"abcde".to_vec());
        assert!(base32_decode("00!!").is_none());
    }

    #[test]
    fn rfc6238_test_vectors() {
        // RFC 6238 appendix B, SHA-1: the secret is the ASCII
        // "12345678901234567890", base32-encoded below. The appendix lists
        // 8-digit codes; the panel issues 6 (docs/api.md), so the expected
        // values are the appendix truncations reduced to 6 digits.
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        assert_eq!(totp_code(secret, 59).as_deref(), Some("287082"));
        assert_eq!(totp_code(secret, 1111111109).as_deref(), Some("081804"));
        assert_eq!(totp_code(secret, 2000000000).as_deref(), Some("279037"));
    }

    #[test]
    fn verification_tolerates_one_step_of_drift() {
        let secret = generate_secret();
        let now = 1_700_000_000;
        let code = totp_code(&secret, now).unwrap();
        assert!(verify_totp(&secret, &code, now));
        // One step in the future and past still verifies.
        assert!(verify_totp(&secret, &code, now + TOTP_PERIOD_SECS));
        assert!(verify_totp(&secret, &code, now - TOTP_PERIOD_SECS));
        assert!(!verify_totp(&secret, &code, now + 2 * TOTP_PERIOD_SECS));
        assert!(!verify_totp(&secret, "000000", now));
    }

    #[test]
    fn backup_codes_normalize_and_hash() {
        let batch = generate_backup_codes();
        assert_eq!(batch.plaintext.len(), BACKUP_CODE_COUNT);
        assert!(batch.plaintext.iter().all(|c| c.len() == 11));
        assert!(batch.hashes.iter().all(|h| h.len() == 43));
        // The same code hashes identically with dashes, spaces or case.
        assert_eq!(
            hash_backup_code(&batch.plaintext[0]),
            hash_backup_code(&batch.plaintext[0].to_lowercase())
        );
        assert_eq!(
            hash_backup_code(&batch.plaintext[0]),
            hash_backup_code(&batch.plaintext[0].replace('-', " - "))
        );
    }
}
