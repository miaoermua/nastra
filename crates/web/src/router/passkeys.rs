//! Passkey (WebAuthn) routes (`docs/api.md`, "Passkey"). Registration needs
//! a session; the authenticate pair runs on the login page without one and
//! shares the login rate limit. Challenges are one-time and expire after
//! five minutes; every verification failure answers `PASSKEY_VERIFICATION_FAILED`
//! without distinguishing the reason, so the endpoint cannot be used to
//! enumerate accounts or credentials.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use nastra_core::db::PasskeyRecord;
use nastra_protocol::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::router::{db_error, now_seconds};
use crate::state::{AppState, SESSION_COOKIE, SESSION_TTL, Session};
use crate::webauthn::{
    AuthenticationCredential, ChallengeKind, CredentialDescriptor, RegistrationCredential,
    b64url_decode, b64url_encode, creation_options, origin_context, request_options,
    verify_assertion, verify_registration,
};
use crate::{client_key, cookie_pair, csrf_cookie, err, require_auth, require_csrf, user_agent_of};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/auth/passkey/register/start", post(register_start))
        .route(
            "/api/v1/auth/passkey/register/finish",
            post(register_finish),
        )
        .route(
            "/api/v1/auth/passkey/authenticate/start",
            post(authenticate_start),
        )
        .route(
            "/api/v1/auth/passkey/authenticate/finish",
            post(authenticate_finish),
        )
        .route("/api/v1/auth/passkeys", get(list_passkeys))
        .route(
            "/api/v1/auth/passkeys/{id}",
            patch(rename_passkey).delete(delete_passkey),
        )
}

/// JSON body shapes.
#[derive(Debug, Deserialize)]
struct RegisterStartBody {
    name: String,
}

#[derive(Debug, Deserialize)]
struct RegisterFinishBody {
    challenge_id: String,
    name: String,
    credential: RegistrationCredential,
}

#[derive(Debug, Deserialize)]
struct AuthenticateStartBody {
    /// Optional: with resident keys the browser can discover credentials
    /// without a username; naming one only narrows `allowCredentials`.
    #[serde(default)]
    username: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AuthenticateFinishBody {
    challenge_id: String,
    credential: AuthenticationCredential,
}

#[derive(Debug, Deserialize)]
struct RenameBody {
    name: String,
}

/// Wire shape of one passkey (`web/packages/api/src/types.ts`).
fn passkey_json(record: &PasskeyRecord) -> Value {
    json!({
        "id": record.id,
        "name": record.name,
        "created_at": record.created_at,
        "last_used_at": record.last_used_at,
    })
}

fn not_supported() -> Response {
    err(
        StatusCode::BAD_REQUEST,
        ErrorCode::PasskeyNotSupported,
        "passkeys are not available on this host (NASTRA_PASSKEYS_DISABLED is set)",
    )
}

fn verification_failed() -> Response {
    err(
        StatusCode::BAD_REQUEST,
        ErrorCode::PasskeyVerificationFailed,
        "passkey verification failed",
    )
}

fn invalid_request(message: impl Into<String>) -> Response {
    err(StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest, message)
}

async fn register_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RegisterStartBody>,
) -> Response {
    if !crate::webauthn::supported() {
        return not_supported();
    }
    let session: Session = match require_csrf(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let name = body.name.trim();
    if name.is_empty() {
        return invalid_request("name is required");
    }
    let user = match state.db.user_by_name(&session.username).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            return err(
                StatusCode::UNAUTHORIZED,
                ErrorCode::Unauthorized,
                "login required",
            );
        }
        Err(e) => return db_error(e),
    };
    let ctx = origin_context(&headers);
    let exclude: Vec<CredentialDescriptor> = match state.db.passkeys_by_user(&user.username).await {
        Ok(records) => records
            .iter()
            .map(|record| CredentialDescriptor {
                id: record.credential_id.clone(),
            })
            .collect(),
        Err(e) => return db_error(e),
    };
    let (id, challenge) = state.passkey_challenges.insert(
        ChallengeKind::Register {
            username: user.username.clone(),
        },
        &ctx,
        now_seconds(),
    );
    // The user id handed to the authenticator is the username bytes.
    let options = creation_options(
        &ctx,
        &challenge,
        &user.username,
        user.username.as_bytes(),
        &exclude,
    );
    Json(json!({ "challenge_id": id, "options": options })).into_response()
}

async fn register_finish(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RegisterFinishBody>,
) -> Response {
    if !crate::webauthn::supported() {
        return not_supported();
    }
    let session: Session = match require_csrf(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let name = body.name.trim();
    if name.is_empty() {
        return invalid_request("name is required");
    }
    let ctx = origin_context(&headers);
    let pending = match state
        .passkey_challenges
        .take(&body.challenge_id, now_seconds())
    {
        Some(pending) => pending,
        None => return invalid_request("challenge unknown or expired"),
    };
    let ChallengeKind::Register { username } = pending.kind else {
        return invalid_request("challenge does not match this flow");
    };
    if username != session.username {
        return invalid_request("challenge does not match this flow");
    }
    let verified = match verify_registration(&body.credential, &pending.challenge, &ctx) {
        Some(verified) => verified,
        None => {
            tracing::warn!(user = %session.username, "audit: passkey registration failed");
            return verification_failed();
        }
    };
    let duplicate = match state
        .db
        .passkey_by_credential_id(&verified.credential_id)
        .await
    {
        Ok(Some(_)) => true,
        Ok(None) => false,
        Err(e) => return db_error(e),
    };
    if duplicate {
        return invalid_request("credential already registered");
    }
    let record = PasskeyRecord {
        id: format!("pk-{}", uuid::Uuid::new_v4().simple()),
        username: session.username.clone(),
        credential_id: verified.credential_id,
        public_key: b64url_encode(&verified.public_key),
        sign_count: verified.sign_count,
        name: name.into(),
        created_at: now_seconds(),
        last_used_at: None,
    };
    if let Err(e) = state.db.create_passkey(&record).await {
        return db_error(e);
    }
    tracing::info!(user = %session.username, passkey = %record.id, "audit: passkey registered");
    Json(passkey_json(&record)).into_response()
}

async fn authenticate_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<AuthenticateStartBody>,
) -> Response {
    if !crate::webauthn::supported() {
        return not_supported();
    }
    let ctx = origin_context(&headers);
    // An unknown username yields the same shape as a known one with no
    // credentials, so the endpoint never reveals whether an account exists.
    let allow: Vec<CredentialDescriptor> = match body.username.as_deref() {
        Some(username) => state
            .db
            .passkeys_by_user(username)
            .await
            .map(|records| {
                records
                    .iter()
                    .map(|record| CredentialDescriptor {
                        id: record.credential_id.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let (id, challenge) =
        state
            .passkey_challenges
            .insert(ChallengeKind::Authenticate, &ctx, now_seconds());
    let options = request_options(&ctx, &challenge, &allow);
    Json(json!({ "challenge_id": id, "options": options })).into_response()
}

async fn authenticate_finish(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<AuthenticateFinishBody>,
) -> Response {
    if !crate::webauthn::supported() {
        return not_supported();
    }
    // Passkey login shares the password login rate limit (docs/access.md).
    let key = client_key(&headers);
    if !state
        .login_limiter
        .check(&key, std::time::SystemTime::now())
    {
        tracing::warn!(client = %key, "audit: passkey login rate limited");
        return err(
            StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::RateLimited,
            "too many login attempts",
        );
    }
    let ctx = origin_context(&headers);
    let pending = match state
        .passkey_challenges
        .take(&body.challenge_id, now_seconds())
    {
        Some(pending) => pending,
        None => return invalid_request("challenge unknown or expired"),
    };
    let ChallengeKind::Authenticate = pending.kind else {
        return invalid_request("challenge does not match this flow");
    };
    let record = match state
        .db
        .passkey_by_credential_id(&body.credential.raw_id)
        .await
    {
        Ok(Some(record)) => record,
        Ok(None) => {
            tracing::warn!("audit: passkey login failed (unknown credential)");
            return verification_failed();
        }
        Err(e) => return db_error(e),
    };
    let stored_key = match b64url_decode(&record.public_key) {
        Some(bytes) => bytes,
        None => return verification_failed(),
    };
    let sign_count = match verify_assertion(
        &body.credential,
        &stored_key,
        record.sign_count,
        &pending.challenge,
        &ctx,
    ) {
        Some(sign_count) => sign_count,
        None => {
            tracing::warn!(user = %record.username, "audit: passkey login failed");
            return verification_failed();
        }
    };
    let user = match state.db.user_by_name(&record.username).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            tracing::warn!(user = %record.username, "audit: passkey owner missing");
            return verification_failed();
        }
        Err(e) => return db_error(e),
    };
    if let Err(e) = state
        .db
        .update_passkey_usage(&record.id, sign_count, now_seconds())
        .await
    {
        return db_error(e);
    }
    // 2FA accounts still owe a code, exactly like the password path
    // (docs/api.md: the finish response mirrors the login response).
    if user.totp_secret.is_some() {
        tracing::info!(user = %user.username, "audit: passkey login needs 2FA code");
        return Json(json!({
            "status": "two_factor_required",
            "username": user.username,
        }))
        .into_response();
    }
    tracing::info!(user = %user.username, "audit: passkey login succeeded");
    state.login_limiter.reset(&key);
    let (session_id, session) = match state
        .create_session(&user.username, user_agent_of(&headers))
        .await
    {
        Ok(pair) => pair,
        Err(e) => return db_error(e),
    };
    let max_age = SESSION_TTL.as_secs() as i64;
    let mut response = Json(json!({ "status": "ok", "username": user.username })).into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        cookie_pair(SESSION_COOKIE, &session_id, max_age)
            .parse()
            .unwrap(),
    );
    response.headers_mut().append(
        header::SET_COOKIE,
        csrf_cookie(&session.csrf_token).parse().unwrap(),
    );
    response
}

async fn list_passkeys(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !crate::webauthn::supported() {
        return not_supported();
    }
    let session = match require_auth(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let records = match state.db.passkeys_by_user(&session.username).await {
        Ok(records) => records,
        Err(e) => return db_error(e),
    };
    Json(json!({
        "passkeys": records.iter().map(passkey_json).collect::<Vec<Value>>(),
    }))
    .into_response()
}

/// Look up one of the caller's own passkeys; foreign ids read as missing so
/// the management endpoints cannot be probed for other users' credentials.
async fn own_passkey(
    state: &AppState,
    session: &Session,
    id: &str,
) -> Result<Option<PasskeyRecord>, Response> {
    match state.db.passkey_by_id(id).await {
        Ok(Some(record)) if record.username == session.username => Ok(Some(record)),
        Ok(_) => Ok(None),
        Err(e) => Err(db_error(e)),
    }
}

async fn rename_passkey(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<RenameBody>,
) -> Response {
    if !crate::webauthn::supported() {
        return not_supported();
    }
    let session: Session = match require_csrf(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let name = body.name.trim();
    if name.is_empty() {
        return invalid_request("name is required");
    }
    let existing = match own_passkey(&state, &session, &id).await {
        Ok(Some(record)) => record,
        Ok(None) => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::PasskeyNotFound,
                format!("passkey {id} not found"),
            );
        }
        Err(resp) => return resp,
    };
    if let Err(e) = state.db.rename_passkey(&existing.id, name).await {
        return db_error(e);
    }
    tracing::info!(user = %session.username, passkey = %existing.id, "audit: passkey renamed");
    let mut record = existing;
    record.name = name.into();
    Json(passkey_json(&record)).into_response()
}

async fn delete_passkey(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !crate::webauthn::supported() {
        return not_supported();
    }
    let session: Session = match require_csrf(&headers, &state).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let existing = match own_passkey(&state, &session, &id).await {
        Ok(Some(record)) => record,
        Ok(None) => {
            return err(
                StatusCode::NOT_FOUND,
                ErrorCode::PasskeyNotFound,
                format!("passkey {id} not found"),
            );
        }
        Err(resp) => return resp,
    };
    let user = match state.db.user_by_name(&session.username).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            return err(
                StatusCode::UNAUTHORIZED,
                ErrorCode::Unauthorized,
                "login required",
            );
        }
        Err(e) => return db_error(e),
    };
    // Removing the last sign-in method is refused: the account keeps at
    // least one non-password method (another passkey or 2FA) —
    // docs/api.md, "Passkey".
    let remaining = match state.db.passkeys_by_user(&session.username).await {
        Ok(records) => records,
        Err(e) => return db_error(e),
    };
    if remaining.len() == 1 && user.totp_secret.is_none() {
        return invalid_request("cannot remove the last sign-in method");
    }
    if let Err(e) = state.db.delete_passkey(&existing.id).await {
        return db_error(e);
    }
    tracing::info!(user = %session.username, passkey = %existing.id, "audit: passkey deleted");
    Json(json!({ "ok": true })).into_response()
}
