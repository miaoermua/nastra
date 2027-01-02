//! Two-factor authentication routes (`docs/api.md`, "2FA"). TOTP over
//! HMAC-SHA1 plus single-use backup codes. Enrolment is two-step: `POST`
//! without a `code` starts it and returns the secret, `otpauth` URI and the
//! backup codes once; `POST` with a `code` confirms and activates. The
//! pending secret lives in memory until confirmed or replaced.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use nastra_core::db::StoredUser;
use serde::Deserialize;
use serde_json::json;

use crate::router::{db_error, now_seconds};
use crate::state::{AppState, Session};
use crate::totp::{
    TwoFactorStatus, generate_backup_codes, generate_secret, hash_backup_code, otpauth_uri,
    verify_totp,
};
use crate::{err, require_auth, require_csrf};

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/v1/auth/2fa",
        get(get_status).post(update_status).delete(delete_status),
    )
}

/// `POST /api/v1/auth/2fa`: empty body starts enrolment, `{ "code" }`
/// confirms it.
#[derive(Debug, Deserialize)]
struct TwoFactorBody {
    #[serde(default)]
    code: Option<String>,
}

/// Verify a login `code`: a 6-digit TOTP or a single-use backup code.
/// Backup codes are consumed on success; a used or unknown code fails.
/// The unit error is deliberate: the caller renders one generic response for
/// every failure mode (docs/api.md), and DB errors are logged here instead.
#[allow(clippy::result_unit_err)]
pub async fn verify_login_code(state: &AppState, user: &StoredUser, code: &str) -> Result<(), ()> {
    let normalized = code.trim();
    if normalized.len() == 6 && normalized.bytes().all(|b| b.is_ascii_digit()) {
        // TOTP path: never consumes backup codes.
        let Some(secret) = user.totp_secret.as_deref() else {
            return Err(());
        };
        if verify_totp(secret, normalized, now_seconds()) {
            Ok(())
        } else {
            Err(())
        }
    } else {
        // Backup code path: only the digest is compared and stored.
        let hash = hash_backup_code(normalized);
        match state.db.consume_backup_code(&user.username, &hash).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(()),
            Err(e) => {
                db_error(e);
                Err(())
            }
        }
    }
}

async fn get_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let session = match require_auth(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let user = match state.db.user_by_name(&session.username).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            return err(
                StatusCode::UNAUTHORIZED,
                nastra_protocol::ErrorCode::Unauthorized,
                "login required",
            );
        }
        Err(e) => return db_error(e),
    };
    let enabled = user.totp_secret.is_some();
    let backup_codes_left = if enabled {
        match state.db.count_unused_backup_codes(&user.username).await {
            Ok(count) => Some(count),
            Err(e) => return db_error(e),
        }
    } else {
        None
    };
    Json(TwoFactorStatus {
        enabled,
        backup_codes_left,
    })
    .into_response()
}

async fn update_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<TwoFactorBody>,
) -> Response {
    let session: Session = match require_csrf(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let user = match state.db.user_by_name(&session.username).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            return err(
                StatusCode::UNAUTHORIZED,
                nastra_protocol::ErrorCode::Unauthorized,
                "login required",
            );
        }
        Err(e) => return db_error(e),
    };

    let code = body
        .code
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty());
    match code {
        // Start enrolment: fresh secret, backup codes, 2FA not yet active.
        None => {
            if user.totp_secret.is_some() {
                return err(
                    StatusCode::BAD_REQUEST,
                    nastra_protocol::ErrorCode::InvalidRequest,
                    "2FA is already enabled",
                );
            }
            let secret = generate_secret();
            let batch = generate_backup_codes();
            // A previous abandoned enrolment is replaced wholesale.
            if let Err(e) = state.db.delete_backup_codes(&user.username).await {
                return db_error(e);
            }
            if let Err(e) = state
                .db
                .insert_backup_codes(&user.username, &batch.hashes, now_seconds())
                .await
            {
                return db_error(e);
            }
            state
                .totp_pending
                .lock()
                .unwrap()
                .insert(user.username.clone(), secret.clone());
            tracing::info!(user = %user.username, "audit: 2FA enrolment started");
            Json(json!({
                "secret": secret,
                "otpauth_uri": otpauth_uri(&user.username, &secret),
                "backup_codes": batch.plaintext,
            }))
            .into_response()
        }
        // Confirm enrolment: the code must match the pending secret.
        Some(code) => {
            let pending = state
                .totp_pending
                .lock()
                .unwrap()
                .get(&user.username)
                .cloned();
            let Some(pending) = pending else {
                return err(
                    StatusCode::BAD_REQUEST,
                    nastra_protocol::ErrorCode::InvalidRequest,
                    "no 2FA enrolment in progress",
                );
            };
            if !verify_totp(&pending, code, now_seconds()) {
                return err(
                    StatusCode::BAD_REQUEST,
                    nastra_protocol::ErrorCode::InvalidRequest,
                    "invalid verification code",
                );
            }
            if let Err(e) = state
                .db
                .set_totp_secret(&user.username, Some(&pending))
                .await
            {
                return db_error(e);
            }
            state.totp_pending.lock().unwrap().remove(&user.username);
            tracing::info!(user = %user.username, "audit: 2FA enabled");
            let backup_codes_left = match state.db.count_unused_backup_codes(&user.username).await {
                Ok(count) => count,
                Err(e) => return db_error(e),
            };
            Json(TwoFactorStatus {
                enabled: true,
                backup_codes_left: Some(backup_codes_left),
            })
            .into_response()
        }
    }
}

async fn delete_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let session: Session = match require_csrf(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let user = match state.db.user_by_name(&session.username).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            return err(
                StatusCode::UNAUTHORIZED,
                nastra_protocol::ErrorCode::Unauthorized,
                "login required",
            );
        }
        Err(e) => return db_error(e),
    };
    if user.totp_secret.is_none() {
        return err(
            StatusCode::BAD_REQUEST,
            nastra_protocol::ErrorCode::InvalidRequest,
            "2FA is not enabled",
        );
    }
    if let Err(e) = state.db.set_totp_secret(&user.username, None).await {
        return db_error(e);
    }
    if let Err(e) = state.db.delete_backup_codes(&user.username).await {
        return db_error(e);
    }
    state.totp_pending.lock().unwrap().remove(&user.username);
    tracing::info!(user = %user.username, "audit: 2FA disabled");
    Json(TwoFactorStatus {
        enabled: false,
        backup_codes_left: None,
    })
    .into_response()
}
