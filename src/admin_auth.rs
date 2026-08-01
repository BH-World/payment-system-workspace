//! Minimal admin authentication for this composed service: a single shared
//! username/password (from env vars) exchanged for a stateless, HMAC-signed
//! bearer token with an expiry. No session store, no password hashing —
//! intentionally simple for a first pass; replace if this ever needs to be
//! more than a single trusted operator's login.

use axum::{
    Json,
    body::Body,
    extract::State,
    http::{Request, StatusCode, header::AUTHORIZATION},
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;

const TOKEN_TTL_SECONDS: u64 = 24 * 60 * 60;

#[derive(Clone)]
pub struct AdminAuthConfig {
    pub username: String,
    pub password: String,
    pub token_secret: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

pub async fn login(
    State(config): State<AdminAuthConfig>,
    Json(request): Json<LoginRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if request.username != config.username || request.password != config.password {
        return Err(StatusCode::UNAUTHORIZED);
    }

    Ok(Json(json!({ "token": issue_token(&config.token_secret) })))
}

/// Rejects the request unless it carries a valid, unexpired admin bearer
/// token. Mount only in front of admin-only routes.
pub async fn require_admin_token(
    State(config): State<AdminAuthConfig>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let token = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));

    match token {
        Some(token) if verify_token(&config.token_secret, token) => next.run(request).await,
        _ => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )
            .into_response(),
    }
}

fn issue_token(secret: &str) -> String {
    let expires_at = unix_now() + TOKEN_TTL_SECONDS;
    let payload = expires_at.to_string();
    let signature = sign(secret, payload.as_bytes());

    format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(payload.as_bytes()),
        URL_SAFE_NO_PAD.encode(signature)
    )
}

fn verify_token(secret: &str, token: &str) -> bool {
    let Some((payload_b64, signature_b64)) = token.split_once('.') else {
        return false;
    };
    let Ok(payload_bytes) = URL_SAFE_NO_PAD.decode(payload_b64) else {
        return false;
    };
    let Ok(signature_bytes) = URL_SAFE_NO_PAD.decode(signature_b64) else {
        return false;
    };

    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(&payload_bytes);
    if mac.verify_slice(&signature_bytes).is_err() {
        return false;
    }

    let Ok(payload_str) = String::from_utf8(payload_bytes) else {
        return false;
    };
    let Ok(expires_at) = payload_str.parse::<u64>() else {
        return false;
    };

    unix_now() <= expires_at
}

fn sign(secret: &str, payload: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(payload);
    mac.finalize().into_bytes().to_vec()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is before the Unix epoch")
        .as_secs()
}
