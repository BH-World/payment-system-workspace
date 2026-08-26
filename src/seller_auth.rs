//! Seller signup/login and session verification.
//!
//! Mirrors `admin_auth`'s stateless HMAC-signed bearer token shape, but
//! (unlike a single fixed admin credential) also does the DB-backed lookup
//! `app_auth` uses for API keys -- a disabled seller must be lockable out
//! without a token-revocation list, the same way disabling an app already
//! works. Session TTL is intentionally much shorter than admin's 24h: a
//! stolen admin token compromises one trusted operator's own session, but a
//! stolen seller token compromises a real third party's storefront and
//! payout configuration.
//!
//! Also includes a minimal login-attempt limiter. Nothing else in this
//! codebase has one because nothing else in this codebase is a public,
//! internet-facing, credential-stuffable login form for real people's
//! accounts -- `admin_auth::login` is a single trusted operator, presumably
//! reached over a controlled channel.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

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
use product::AppScope;
use serde_json::json;
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

use crate::sellers::{LoginRequest, SellerError, SellerService, SellerStatus, SignupRequest};

type HmacSha256 = Hmac<Sha256>;

const TOKEN_TTL_SECONDS: u64 = 4 * 60 * 60;
const MAX_ATTEMPTS: u32 = 10;
const ATTEMPT_WINDOW: Duration = Duration::from_secs(15 * 60);

#[derive(Clone)]
pub struct SellerAuthConfig {
    pub sellers: SellerService,
    pub token_secret: String,
    pub limiter: LoginAttemptLimiter,
}

/// Extracted by handlers that need the seller's own identity directly
/// (connect-account flows), as opposed to `AppScope`, which is what the
/// product crate's catalog/purchase routes read.
#[derive(Debug, Clone, Copy)]
pub struct CurrentSeller(pub Uuid);

pub async fn signup(
    State(config): State<SellerAuthConfig>,
    Json(request): Json<SignupRequest>,
) -> Result<Json<serde_json::Value>, SellerAuthError> {
    let (seller, _app) = config.sellers.signup(request).await?;
    let token = issue_token(&config.token_secret, seller.id);
    Ok(Json(json!({ "seller": seller, "token": token })))
}

pub async fn login(
    State(config): State<SellerAuthConfig>,
    Json(request): Json<LoginRequest>,
) -> Result<Json<serde_json::Value>, SellerAuthError> {
    if !config.limiter.check_and_record(&request.email) {
        return Err(SellerAuthError::TooManyAttempts);
    }

    let seller = config
        .sellers
        .authenticate(&request.email, &request.password)
        .await?
        .ok_or(SellerAuthError::InvalidCredentials)?;

    config.limiter.clear(&request.email);
    let token = issue_token(&config.token_secret, seller.id);
    Ok(Json(json!({ "seller": seller, "token": token })))
}

/// Rejects the request unless it carries a valid, unexpired seller bearer
/// token for an active seller, then inserts both `AppScope` (for the
/// product crate's existing catalog/purchase routes) and `CurrentSeller`
/// (for connect-account routes that need the seller's own id) into request
/// extensions.
pub async fn require_seller_session(
    State(config): State<SellerAuthConfig>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let Some(token) = extract_token(&request) else {
        return unauthorized("missing seller session token");
    };
    let Some(seller_id) = verify_token(&config.token_secret, &token) else {
        return unauthorized("invalid or expired seller session token");
    };

    let seller = match config.sellers.get(seller_id).await {
        Ok(seller) => seller,
        Err(SellerError::NotFound(_)) => return unauthorized("seller not found"),
        Err(error) => {
            tracing::error!(%error, "seller lookup failed");
            return internal_error();
        }
    };
    if seller.status != SellerStatus::Active {
        return unauthorized("seller account is disabled");
    }

    let app_id = match config.sellers.app_id_for(seller_id).await {
        Ok(app_id) => app_id,
        Err(error) => {
            tracing::error!(%error, "failed to resolve seller's app scope");
            return internal_error();
        }
    };

    request.extensions_mut().insert(AppScope(app_id));
    request.extensions_mut().insert(CurrentSeller(seller_id));
    next.run(request).await
}

fn extract_token(request: &Request<Body>) -> Option<String> {
    request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::to_string)
}

fn issue_token(secret: &str, seller_id: Uuid) -> String {
    let expires_at = unix_now() + TOKEN_TTL_SECONDS;
    let payload = format!("{seller_id}|{expires_at}");
    let signature = sign(secret, payload.as_bytes());

    format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(payload.as_bytes()),
        URL_SAFE_NO_PAD.encode(signature)
    )
}

fn verify_token(secret: &str, token: &str) -> Option<Uuid> {
    let (payload_b64, signature_b64) = token.split_once('.')?;
    let payload_bytes = URL_SAFE_NO_PAD.decode(payload_b64).ok()?;
    let signature_bytes = URL_SAFE_NO_PAD.decode(signature_b64).ok()?;

    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(&payload_bytes);
    mac.verify_slice(&signature_bytes).ok()?;

    let payload_str = String::from_utf8(payload_bytes).ok()?;
    let (seller_id_str, expires_at_str) = payload_str.split_once('|')?;
    let expires_at: u64 = expires_at_str.parse().ok()?;
    if unix_now() > expires_at {
        return None;
    }

    Uuid::parse_str(seller_id_str).ok()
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

fn unauthorized(message: &str) -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({ "error": message }))).into_response()
}

fn internal_error() -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "internal error" })),
    )
        .into_response()
}

/// A crude in-memory per-email attempt counter. Explicitly not meant to
/// survive a restart or work across multiple instances of this service --
/// it exists to blunt naive credential-stuffing against a single process,
/// not as a complete defense. A distributed/persistent limiter is the
/// upgrade path if this deployment ever runs more than one instance.
#[derive(Clone, Default)]
pub struct LoginAttemptLimiter {
    attempts: std::sync::Arc<Mutex<HashMap<String, Vec<Instant>>>>,
}

impl LoginAttemptLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records this attempt and returns whether it's allowed to proceed.
    fn check_and_record(&self, email: &str) -> bool {
        let key = email.trim().to_lowercase();
        let now = Instant::now();
        let mut attempts = self.attempts.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = attempts.entry(key).or_default();
        entry.retain(|&attempt| now.duration_since(attempt) < ATTEMPT_WINDOW);

        if entry.len() as u32 >= MAX_ATTEMPTS {
            return false;
        }
        entry.push(now);
        true
    }

    fn clear(&self, email: &str) {
        let key = email.trim().to_lowercase();
        let mut attempts = self.attempts.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        attempts.remove(&key);
    }
}

pub enum SellerAuthError {
    Seller(SellerError),
    InvalidCredentials,
    TooManyAttempts,
}

impl From<SellerError> for SellerAuthError {
    fn from(error: SellerError) -> Self {
        Self::Seller(error)
    }
}

impl IntoResponse for SellerAuthError {
    fn into_response(self) -> Response {
        match self {
            Self::Seller(SellerError::EmailTaken) => (
                StatusCode::CONFLICT,
                Json(json!({ "error": "An account with this email already exists" })),
            )
                .into_response(),
            Self::Seller(error) => {
                tracing::error!(%error, "seller auth error");
                internal_error()
            }
            Self::InvalidCredentials => (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Invalid email or password" })),
            )
                .into_response(),
            Self::TooManyAttempts => (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "error": "Too many login attempts, try again later" })),
            )
                .into_response(),
        }
    }
}
