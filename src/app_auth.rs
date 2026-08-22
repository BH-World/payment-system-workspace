//! Turns an app's API key into the [`AppScope`] that the product crate's
//! app-scoped routes require.
//!
//! Mirrors `admin_auth` in shape but not in trust: an admin token is a
//! short-lived credential for one human operator, whereas an API key is a
//! long-lived machine credential for one tenant, and it decides *which
//! rows* a request may touch rather than merely whether it may proceed.

use axum::{
    Json,
    body::Body,
    extract::State,
    http::{Request, StatusCode, header::AUTHORIZATION},
    middleware::Next,
    response::{IntoResponse, Response},
};
use product::AppScope;
use serde_json::json;

use crate::apps::AppService;

/// Header an integrating app presents its key in.
pub const API_KEY_HEADER: &str = "x-api-key";

/// Rejects the request unless it carries a valid API key for an active app,
/// and inserts that app's [`AppScope`] into the request extensions.
///
/// Every downstream handler reads the scope from extensions rather than from
/// the request body or path, so an app cannot name a different app's id and
/// have it honoured.
pub async fn require_api_key(
    State(apps): State<AppService>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let Some(api_key) = extract_api_key(&request) else {
        return unauthorized("missing api key");
    };

    match apps.authenticate(&api_key).await {
        Ok(Some(app)) => {
            request.extensions_mut().insert(AppScope(app.id));
            next.run(request).await
        }
        Ok(None) => unauthorized("invalid api key"),
        Err(error) => {
            tracing::error!(%error, "api key lookup failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Database error" })),
            )
                .into_response()
        }
    }
}

/// Accepts either `X-API-Key: psk_...` or `Authorization: Bearer psk_...`.
/// The bearer form is there because most HTTP clients and SDKs reach for it
/// by default; both carry exactly the same credential.
fn extract_api_key(request: &Request<Body>) -> Option<String> {
    if let Some(value) = request
        .headers()
        .get(API_KEY_HEADER)
        .and_then(|value| value.to_str().ok())
    {
        return Some(value.to_string());
    }

    request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::to_string)
}

fn unauthorized(message: &str) -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({ "error": message }))).into_response()
}
