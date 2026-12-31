//! In-memory accounts and device tokens.
//!
//! DECISION (v0.1): Nastra uses its own accounts, not PAM. Each Nastra user is
//! linked to an existing Linux user by the administrator; mapping to root is
//! forbidden per `docs/security.md`. Passwords use argon2id with a random salt.

use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AuthError {
    #[error("user not found")]
    UserNotFound,
    #[error("username already exists")]
    UserExists,
    #[error("invalid password")]
    InvalidPassword,
    #[error("invalid credentials")]
    InvalidCredentials,
    #[error("token revoked or unknown")]
    InvalidToken,
    #[error("password hashing failed: {0}")]
    Hash(String),
}

/// An in-memory Nastra account.
#[derive(Debug, Clone)]
pub struct User {
    pub username: String,
    pub linux_user: String,
    pub password_hash: String,
}

/// Hash a password with argon2id and a fresh random salt.
pub fn hash_password(password: &str) -> Result<String, AuthError> {
    let params = Params::DEFAULT;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| AuthError::Hash(e.to_string()))
}

/// Verify a password against a stored PHC hash string.
pub fn verify_password(password: &str, hash: &str) -> Result<(), AuthError> {
    let parsed = PasswordHash::new(hash).map_err(|e| AuthError::Hash(e.to_string()))?;
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .map_err(|_| AuthError::InvalidPassword)
}

/// A revocable per-device token; only its SHA-256 digest is stored.
#[derive(Debug, Clone)]
pub struct DeviceToken {
    pub id: String,
    pub username: String,
    pub digest: String,
    pub created_at: u64,
    pub revoked: bool,
}

/// Simple thread-safe in-memory user and token store.
#[derive(Clone, Default)]
pub struct UserStore {
    inner: Arc<RwLock<UserStoreInner>>,
}

#[derive(Default)]
struct UserStoreInner {
    users: HashMap<String, User>,
    tokens: HashMap<String, DeviceToken>,
}

impl UserStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a user bound to an existing non-root Linux user.
    pub fn add_user(
        &self,
        username: impl Into<String>,
        linux_user: impl Into<String>,
        password: &str,
    ) -> Result<(), AuthError> {
        let username = username.into();
        let linux_user = linux_user.into();
        if linux_user == "root" || linux_user.is_empty() {
            return Err(AuthError::Hash(
                "linux user must be a non-root account".into(),
            ));
        }
        let password_hash = hash_password(password)?;
        let mut inner = self.inner.write().expect("user store lock poisoned");
        if inner.users.contains_key(&username) {
            return Err(AuthError::UserExists);
        }
        inner.users.insert(
            username.clone(),
            User {
                username,
                linux_user,
                password_hash,
            },
        );
        Ok(())
    }

    pub fn user(&self, username: &str) -> Option<User> {
        self.inner
            .read()
            .expect("user store lock poisoned")
            .users
            .get(username)
            .cloned()
    }

    pub fn authenticate(&self, username: &str, password: &str) -> Result<User, AuthError> {
        let user = self.user(username).ok_or(AuthError::InvalidCredentials)?;
        match verify_password(password, &user.password_hash) {
            Ok(()) => Ok(user),
            Err(AuthError::InvalidPassword) => Err(AuthError::InvalidCredentials),
            Err(e) => Err(e),
        }
    }

    pub fn set_password(&self, username: &str, password: &str) -> Result<(), AuthError> {
        let hash = hash_password(password)?;
        let mut inner = self.inner.write().expect("user store lock poisoned");
        let user = inner
            .users
            .get_mut(username)
            .ok_or(AuthError::UserNotFound)?;
        user.password_hash = hash;
        Ok(())
    }

    /// Issue a new per-device token and return its plaintext secret once.
    pub fn issue_token(&self, username: &str) -> Result<(String, String), AuthError> {
        if self.user(username).is_none() {
            return Err(AuthError::UserNotFound);
        }
        let secret = format!("nt_{}", Uuid::new_v4().simple());
        let digest = token_digest(&secret);
        let id = Uuid::new_v4().to_string();
        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut inner = self.inner.write().expect("user store lock poisoned");
        inner.tokens.insert(
            digest.clone(),
            DeviceToken {
                id: id.clone(),
                username: username.into(),
                digest,
                created_at,
                revoked: false,
            },
        );
        Ok((id, secret))
    }

    pub fn verify_token(&self, secret: &str) -> Result<String, AuthError> {
        let inner = self.inner.read().expect("user store lock poisoned");
        let token = inner
            .tokens
            .get(&token_digest(secret))
            .ok_or(AuthError::InvalidToken)?;
        if token.revoked {
            return Err(AuthError::InvalidToken);
        }
        Ok(token.username.clone())
    }

    pub fn revoke_token(&self, id: &str) -> bool {
        let mut inner = self.inner.write().expect("user store lock poisoned");
        if let Some(token) = inner.tokens.values_mut().find(|t| t.id == id) {
            token.revoked = true;
            true
        } else {
            false
        }
    }
}

fn token_digest(secret: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hasher.finalize())
}

/// Counter used for per-client login rate limiting.
#[derive(Debug, Clone)]
pub struct LoginLimiter {
    attempts: Arc<RwLock<HashMap<String, (u32, SystemTime)>>>,
    max_attempts: u32,
    window: Duration,
}

impl LoginLimiter {
    pub fn new(max_attempts: u32, window: Duration) -> Self {
        Self {
            attempts: Arc::new(RwLock::new(HashMap::new())),
            max_attempts,
            window,
        }
    }

    /// Returns false when the caller has exceeded the limit in the current window.
    pub fn check(&self, key: &str, now: SystemTime) -> bool {
        let mut attempts = self.attempts.write().expect("limiter lock poisoned");
        match attempts.get_mut(key) {
            Some((count, first))
                if now.duration_since(*first).unwrap_or_default() < self.window =>
            {
                if *count >= self.max_attempts {
                    false
                } else {
                    *count += 1;
                    true
                }
            }
            _ => {
                attempts.insert(key.to_string(), (1, now));
                true
            }
        }
    }

    pub fn reset(&self, key: &str) {
        self.attempts
            .write()
            .expect("limiter lock poisoned")
            .remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argon2id_hash_and_verify() {
        let hash = hash_password("correct horse battery staple").unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password("correct horse battery staple", &hash).is_ok());
        assert_eq!(
            verify_password("wrong", &hash),
            Err(AuthError::InvalidPassword)
        );
    }

    #[test]
    fn user_store_lifecycle_and_tokens() {
        let store = UserStore::new();
        assert_eq!(
            store.add_user("admin", "root", "pw"),
            Err(AuthError::Hash(
                "linux user must be a non-root account".into()
            ))
        );
        store.add_user("admin", "miaoer", "s3cret").unwrap();
        assert_eq!(
            store.authenticate("admin", "s3cret").unwrap().linux_user,
            "miaoer"
        );
        assert!(matches!(
            store.authenticate("admin", "nope"),
            Err(AuthError::InvalidCredentials)
        ));

        let (id, secret) = store.issue_token("admin").unwrap();
        assert_eq!(store.verify_token(&secret), Ok("admin".into()));
        assert!(store.revoke_token(&id));
        assert_eq!(store.verify_token(&secret), Err(AuthError::InvalidToken));

        store.set_password("admin", "new-pw").unwrap();
        assert!(store.authenticate("admin", "new-pw").is_ok());
    }

    #[test]
    fn login_limiter_blocks_after_max_attempts() {
        let now = SystemTime::now();
        let limiter = LoginLimiter::new(3, Duration::from_secs(60));
        assert!(limiter.check("1.2.3.4", now));
        assert!(limiter.check("1.2.3.4", now));
        assert!(limiter.check("1.2.3.4", now));
        assert!(!limiter.check("1.2.3.4", now));
        assert!(!limiter.check("1.2.3.4", now + Duration::from_secs(30)));
        assert!(limiter.check("1.2.3.4", now + Duration::from_secs(61)));
    }
}
