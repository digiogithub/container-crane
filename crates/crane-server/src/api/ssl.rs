//! `/api/ssl`: the HTTPS listener's certificate and whether plain HTTP is served.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use serde::{Deserialize, Serialize};

use super::auth::Auth;
use super::error::{ApiError, ApiResult, parse_body};
use crate::state::AppState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SslSettings {
    cert_path: String,
    key_path: String,
    self_signed: bool,
    http_enabled: bool,
    /// Set by `--tls-cert`/`--tls-key`: uploads are refused.
    managed_by_flags: bool,
    https_enabled: bool,
}

#[derive(Debug, Deserialize)]
struct SslUpdate {
    #[serde(default)]
    cert: Option<String>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    httpenabled: Option<bool>,
}

async fn current(state: &AppState) -> SslSettings {
    let c = state.config();
    let flags = c.tls_cert.is_some();
    let (cp, kp) = match (&c.tls_cert, &c.tls_key) {
        (Some(a), Some(b)) => (a.clone(), b.clone()),
        _ => crate::tls::managed_paths(&c.data),
    };
    SslSettings {
        cert_path: cp.display().to_string(),
        key_path: kp.display().to_string(),
        self_signed: !flags && !crate::tls::managed_uploaded(&c.data),
        http_enabled: !c.http_disabled && state.runtime_settings().await.http_enabled != Some(false),
        managed_by_flags: flags,
        https_enabled: !c.https_disabled,
    }
}

/// `GET /api/ssl` (admin).
pub async fn get(State(state): State<AppState>, auth: Auth) -> ApiResult<Json<SslSettings>> {
    auth.require_admin()?;
    Ok(Json(current(&state).await))
}

/// Checks that `cert` and `key` are PEM and belong together.
fn validate(cert: &[u8], key: &[u8]) -> ApiResult<()> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert)
        .collect::<Result<_, _>>()
        .map_err(|_| ApiError::bad_request("cert is not a PEM certificate chain"))?;
    if certs.is_empty() {
        return Err(ApiError::bad_request("cert is not a PEM certificate chain"));
    }
    let key = PrivateKeyDer::from_pem_slice(key).map_err(|_| ApiError::bad_request("key is not a PEM private key"))?;
    rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(ApiError::internal)?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| ApiError::bad_request(format!("The certificate and key do not match: {e}")))?;
    Ok(())
}

/// `PUT /api/ssl` (admin) `{cert, key, httpEnabled}`: PEM contents. The certificate is
/// stored under `<data>/certs/` and the running HTTPS listener switches to it at once;
/// `httpEnabled` takes effect on the next start (HTTPS must be on to turn HTTP off).
pub async fn update(State(state): State<AppState>, auth: Auth, body: Bytes) -> ApiResult<Json<SslSettings>> {
    auth.require_admin()?;
    let p: SslUpdate = parse_body(&body)?;
    let c = state.config();
    match (p.cert.filter(|s| !s.trim().is_empty()), p.key.filter(|s| !s.trim().is_empty())) {
        (None, None) => {}
        (Some(cert), Some(key)) => {
            if c.tls_cert.is_some() {
                return Err(ApiError::conflict("The certificate is set by --tls-cert/--tls-key"));
            }
            validate(cert.as_bytes(), key.as_bytes())?;
            crate::tls::store_uploaded(&c.data, cert.as_bytes(), key.as_bytes()).map_err(ApiError::internal)?;
            if let Some(https) = state.https() {
                https.reload_from_pem(cert.into_bytes(), key.into_bytes()).await.map_err(ApiError::internal)?;
            }
        }
        _ => return Err(ApiError::bad_request("cert and key must be given together")),
    }
    if let Some(h) = p.httpenabled {
        if !h && c.https_disabled {
            return Err(ApiError::bad_request("HTTPS is disabled: plain HTTP cannot be turned off too"));
        }
        let mut s = state.runtime_settings().await;
        s.http_enabled = Some(h);
        state.set_runtime_settings(&s).await.map_err(ApiError::internal)?;
    }
    Ok(Json(current(&state).await))
}
