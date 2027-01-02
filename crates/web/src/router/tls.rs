//! Certificate and TLS routes (`docs/api.md` "证书与 TLS").
//!
//! - `GET /api/v1/network/certificates` — active certificate metadata.
//! - `GET /api/v1/network/certificates/ca` — download the device CA PEM.
//! - `POST /api/v1/network/certificates/import` — import cert + key.
//! - `POST /api/v1/network/certificates/self-signed` — switch to / regenerate
//!   the self-signed certificate.
//! - `GET/PUT /api/v1/network/tls` — HTTPS and 80/443 redirect toggles plus
//!   listener states.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use tracing::info;

use crate::err;
use crate::router::{PERM_NETWORK_READ, PERM_NETWORK_WRITE, authorize, authorize_csrf, db_error};
use crate::state::AppState;
use crate::tls::{self, SETTING_HTTPS_ENABLED, SETTING_REDIRECT_ENABLED, TlsSettings};
use nastra_protocol::ErrorCode;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/network/tls", get(get_tls).put(put_tls))
        .route("/api/v1/network/certificates", get(get_certificates))
        .route("/api/v1/network/certificates/ca", get(download_ca))
        .route("/api/v1/network/certificates/import", post(import))
        .route(
            "/api/v1/network/certificates/self-signed",
            post(self_signed),
        )
}

/// Make sure a certificate exists before reading metadata (first boot after
/// an upgrade, before the startup bootstrap has run in tests).
fn ensure_cert(state: &AppState) -> Result<Option<tls::CertInfo>, Response> {
    let dir = state.tls.certs_dir();
    match tls::load_info(&dir) {
        Ok(Some(info)) => Ok(Some(info)),
        Ok(None) => state.tls.ensure_if_missing().map_err(|error| {
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                format!("cannot create self-signed certificate: {error}"),
            )
        }),
        Err(error) => Err(err(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            format!("cannot read certificate: {error}"),
        )),
    }
}

async fn get_certificates(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_NETWORK_READ).await {
        return resp;
    }
    match ensure_cert(&state) {
        Ok(info) => {
            let certificates: Vec<tls::CertInfo> = info.into_iter().collect();
            Json(serde_json::json!({ "certificates": certificates })).into_response()
        }
        Err(resp) => resp,
    }
}

async fn download_ca(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_NETWORK_READ).await {
        return resp;
    }
    if let Err(resp) = ensure_cert(&state) {
        return resp;
    }
    match tls::ca_pem(&state.tls.certs_dir()) {
        Some(pem) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/x-pem-file".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"nastra-device-ca.crt\"".to_string(),
                ),
            ],
            pem,
        )
            .into_response(),
        None => err(
            StatusCode::NOT_FOUND,
            ErrorCode::ServiceNotFound,
            "no device CA certificate is available",
        ),
    }
}

async fn get_tls(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = authorize(&headers, &state, PERM_NETWORK_READ).await {
        return resp;
    }
    if let Err(resp) = ensure_cert(&state) {
        return resp;
    }
    Json(state.tls.status()).into_response()
}

#[derive(Debug, Deserialize)]
struct TlsPatch {
    #[serde(default)]
    https_enabled: Option<bool>,
    #[serde(default)]
    redirect_enabled: Option<bool>,
}

async fn put_tls(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<TlsPatch>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_NETWORK_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    if body.https_enabled.is_none() && body.redirect_enabled.is_none() {
        return err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            "at least one of https_enabled or redirect_enabled is required",
        );
    }
    let current = state.tls.settings();
    let next = TlsSettings {
        https_enabled: body.https_enabled.unwrap_or(current.https_enabled),
        redirect_enabled: body.redirect_enabled.unwrap_or(current.redirect_enabled),
    };
    if next.https_enabled
        && let Err(error) = state.tls.bootstrap_certs()
    {
        return err(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            format!("cannot prepare TLS certificate: {error}"),
        );
    }

    let store_result = async {
        state
            .db
            .set_setting(
                SETTING_HTTPS_ENABLED,
                if next.https_enabled { "true" } else { "false" },
            )
            .await?;
        state
            .db
            .set_setting(
                SETTING_REDIRECT_ENABLED,
                if next.redirect_enabled {
                    "true"
                } else {
                    "false"
                },
            )
            .await?;
        Ok::<(), nastra_core::db::DbError>(())
    }
    .await;
    if let Err(e) = store_result {
        return db_error(e);
    }

    state.tls.set_settings(next);
    state.tls.reconcile().await;
    info!(
        user = %session.username,
        https_enabled = next.https_enabled,
        redirect_enabled = next.redirect_enabled,
        "audit: tls settings updated"
    );
    Json(state.tls.status()).into_response()
}

#[derive(Debug, Deserialize)]
struct ImportBody {
    cert: String,
    key: String,
}

async fn import(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ImportBody>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_NETWORK_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let dir = state.tls.certs_dir().to_path_buf();
    let imported =
        tokio::task::spawn_blocking(move || tls::import_cert(&dir, &body.cert, &body.key)).await;
    let info = match imported {
        Ok(Ok(info)) => info,
        Ok(Err(error)) => {
            return err(StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest, error);
        }
        Err(error) => {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                format!("certificate import failed: {error}"),
            );
        }
    };
    if let Err(error) = state.tls.reload_cert() {
        return err(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            format!("cannot activate imported certificate: {error}"),
        );
    }
    info!(user = %session.username, domain = %info.domain, "audit: certificate imported");
    Json(serde_json::json!({ "ok": true, "certificate": info })).into_response()
}

#[derive(Debug, Default, Deserialize)]
struct SelfSignedBody {
    #[serde(default)]
    regenerate: bool,
}

async fn self_signed(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Option<Json<SelfSignedBody>>,
) -> Response {
    let session = match authorize_csrf(&headers, &state, PERM_NETWORK_WRITE).await {
        Ok(session) => session,
        Err(resp) => return resp,
    };
    let regenerate = body.map(|Json(body)| body.regenerate).unwrap_or(false);
    let dir = state.tls.certs_dir().to_path_buf();
    let result = tokio::task::spawn_blocking(move || tls::use_self_signed(&dir, regenerate)).await;
    let info = match result {
        Ok(Ok(info)) => info,
        Ok(Err(error)) => {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                error,
            );
        }
        Err(error) => {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                format!("self-signed certificate operation failed: {error}"),
            );
        }
    };
    if let Err(error) = state.tls.reload_cert() {
        return err(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            format!("cannot activate self-signed certificate: {error}"),
        );
    }
    info!(
        user = %session.username,
        regenerate,
        "audit: self-signed certificate activated"
    );
    Json(serde_json::json!({ "ok": true, "certificate": info })).into_response()
}
