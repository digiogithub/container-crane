//! API error type: JSON body `{"message", "details"}` like the reference API.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: &'static str,
    pub details: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.details.is_empty() {
            f.write_str(self.message)
        } else {
            write!(f, "{}: {}", self.message, self.details)
        }
    }
}

impl ApiError {
    pub fn new(status: StatusCode, message: &'static str, details: impl Into<String>) -> Self {
        Self { status, message, details: details.into() }
    }

    pub fn bad_request(details: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "Invalid request payload", details)
    }

    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "Unauthorized", "A valid authorisation token is missing")
    }

    pub fn forbidden(details: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "Access denied", details)
    }

    pub fn not_found(details: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "Not found", details)
    }

    pub fn conflict(details: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "Conflict", details)
    }

    pub fn too_many() -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, "Too many requests", "Try again later")
    }

    pub fn internal(e: impl std::fmt::Display) -> Self {
        tracing::error!(error = %e, "internal error");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error", "")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "message": self.message, "details": self.details }))).into_response()
    }
}

impl From<crane_store::StoreError> for ApiError {
    fn from(e: crane_store::StoreError) -> Self {
        match e {
            crane_store::StoreError::NotFound => ApiError::not_found("Object not found"),
            crane_store::StoreError::Conflict(d) => ApiError::conflict(d),
            other => ApiError::internal(other),
        }
    }
}

/// Parses a body case-insensitively (ADR 0008).
pub fn parse_body<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    crane_compat::input::parse(body).map_err(|e| ApiError::bad_request(e.to_string()))
}

pub type ApiResult<T> = Result<T, ApiError>;
