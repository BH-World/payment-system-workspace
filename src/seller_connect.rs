//! Connecting a seller's own Stripe/PayPal account.
//!
//! Stripe: classic OAuth (`connect.stripe.com/oauth/authorize` -> exchange
//! `code` for `stripe_user_id`). Deliberately not Connect Onboarding /
//! Account Links -- that needs the `connect` Stripe SDK feature and puts
//! more KYC liability on the platform; OAuth needs neither, at the cost of
//! being Stripe's currently-deprecated-in-spirit path for brand-new
//! platforms. We only ever keep `stripe_user_id` (a public account id, not
//! a secret) -- the OAuth response's `access_token` is discarded, since
//! destination charges (`transfer_data.destination`) route funds using the
//! platform's own secret key, never the connected account's.
//!
//! PayPal: Partner Referrals. Requires PayPal to have approved this
//! deployment as a partner first -- until then, `paypal/start` will fail
//! with whatever error PayPal's API reports for an unauthorized partner.
//! Onboarding completion is driven by `payments_receivable` +
//! `primary_email_confirmed` on a merchant-integration status check, not by
//! "the return-url redirect fired" -- see
//! `back/paypal/src/partner_referrals.rs`.
//!
//! Both providers' account-lifecycle webhooks
//! (`account.application.deauthorized`, `MERCHANT.ONBOARDING.COMPLETED`)
//! are handled here, on dedicated endpoints -- not folded into the existing
//! product-crate webhook routes, which are deliberately ignorant of
//! sellers/apps entirely. Hugo needs to register these as additional
//! webhook endpoints in each provider's dashboard; see `INTEGRATION.md`.

use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use paypal_payment::{PayPalGateway, PayPalWebhookHeaders};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use stripe_payment::StripeGateway;
use uuid::Uuid;

use crate::seller_auth::CurrentSeller;
use crate::seller_payment_accounts::{SellerPaymentAccountService, SellerPaymentProvider};

type HmacSha256 = Hmac<Sha256>;

/// Signed `state`/CSRF-token TTL. Short: this only spans a browser redirect
/// out to Stripe/PayPal and back.
const STATE_TTL_SECONDS: u64 = 15 * 60;

#[derive(Clone)]
pub struct SellerConnectConfig {
    pub accounts: SellerPaymentAccountService,
    pub http_client: reqwest::Client,
    pub state_secret: String,
    pub frontend_redirect_base: String,

    pub stripe_secret_key: String,
    pub stripe_connect_client_id: String,
    pub stripe_connect_redirect_uri: String,
    pub stripe_connect_webhook_secret: String,

    pub paypal_gateway: Arc<PayPalGateway>,
    pub paypal_partner_id: String,
    pub paypal_partner_referral_return_url: String,
    pub paypal_partner_webhook_id: String,
}

/// The two routes that start a connect flow -- these run on behalf of the
/// logged-in seller (`Extension<CurrentSeller>`), so the caller must wrap
/// this in `seller_auth::require_seller_session` before mounting it.
pub fn authenticated_routes(config: SellerConnectConfig) -> Router {
    Router::new()
        .route("/seller/connect/stripe/start", post(stripe_start))
        .route("/seller/connect/paypal/start", post(paypal_start))
        .route("/seller/connect/status", get(connect_status))
        .with_state(config)
}

async fn connect_status(
    State(config): State<SellerConnectConfig>,
    Extension(CurrentSeller(seller_id)): Extension<CurrentSeller>,
) -> Result<Json<serde_json::Value>, ConnectError> {
    let statuses = config
        .accounts
        .status_for_seller(seller_id)
        .await
        .map_err(|e| ConnectError(e.to_string()))?;

    Ok(Json(json!({ "accounts": statuses })))
}

/// OAuth/onboarding redirects and provider webhooks. Unauthenticated by
/// necessity (a browser redirect from Stripe/PayPal, or a provider's own
/// server, carries no seller session) -- identity here comes from the
/// signed `state` param or the provider's own webhook signature instead.
pub fn public_routes(config: SellerConnectConfig) -> Router {
    Router::new()
        .route("/seller/connect/stripe/callback", get(stripe_callback))
        .route("/seller/connect/stripe/webhook", post(stripe_webhook))
        .route("/seller/connect/paypal/return", get(paypal_return))
        .route("/seller/connect/paypal/webhook", post(paypal_webhook))
        .with_state(config)
}

// ---- Stripe ----------------------------------------------------------

async fn stripe_start(
    State(config): State<SellerConnectConfig>,
    Extension(CurrentSeller(seller_id)): Extension<CurrentSeller>,
) -> Result<Json<serde_json::Value>, ConnectError> {
    let state = sign_state(&config.state_secret, seller_id);

    let mut url = reqwest::Url::parse("https://connect.stripe.com/oauth/authorize")
        .expect("static URL is valid");
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &config.stripe_connect_client_id)
        .append_pair("scope", "read_write")
        .append_pair("redirect_uri", &config.stripe_connect_redirect_uri)
        .append_pair("state", &state);

    Ok(Json(json!({ "authorize_url": url.to_string() })))
}

#[derive(Debug, Deserialize)]
struct StripeCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// Redirects the browser back to the seller dashboard either way -- this is
/// a page the seller's browser lands on directly, not an API call a
/// frontend can inspect a JSON error from.
async fn stripe_callback(
    State(config): State<SellerConnectConfig>,
    Query(query): Query<StripeCallbackQuery>,
) -> Response {
    if query.error.is_some() {
        return redirect_to(&config, "stripe", "denied");
    }
    let (Some(code), Some(state)) = (query.code, query.state) else {
        return redirect_to(&config, "stripe", "invalid_request");
    };
    let Some(seller_id) = verify_state(&config.state_secret, &state) else {
        return redirect_to(&config, "stripe", "invalid_state");
    };

    match exchange_stripe_oauth_code(&config, &code).await {
        Ok(stripe_account_id) => {
            if let Err(error) = config
                .accounts
                .upsert_onboarded(seller_id, SellerPaymentProvider::Stripe, &stripe_account_id)
                .await
            {
                tracing::error!(%error, "failed to record connected stripe account");
                return redirect_to(&config, "stripe", "internal_error");
            }
            redirect_to(&config, "stripe", "connected")
        }
        Err(error) => {
            tracing::warn!(%error, "stripe oauth code exchange failed");
            redirect_to(&config, "stripe", "exchange_failed")
        }
    }
}

#[derive(Debug, Deserialize)]
struct StripeOAuthTokenResponse {
    stripe_user_id: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

async fn exchange_stripe_oauth_code(
    config: &SellerConnectConfig,
    code: &str,
) -> Result<String, String> {
    let response = config
        .http_client
        .post("https://connect.stripe.com/oauth/token")
        .form(&[
            ("client_secret", config.stripe_secret_key.as_str()),
            ("code", code),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await
        .map_err(|e| e.to_string())?;

    let payload = response
        .json::<StripeOAuthTokenResponse>()
        .await
        .map_err(|e| e.to_string())?;

    if let Some(error) = payload.error {
        return Err(format!(
            "{error}: {}",
            payload.error_description.unwrap_or_default()
        ));
    }

    payload
        .stripe_user_id
        .ok_or_else(|| "stripe oauth response missing stripe_user_id".to_string())
}

/// Stripe Connect account-lifecycle events. A dedicated endpoint separate
/// from the product crate's own `/products/webhooks/stripe` -- see the
/// module doc comment. Hugo must register this URL against
/// `account.application.deauthorized` in the Stripe dashboard; the secret
/// it's signed with (`STRIPE_CONNECT_WEBHOOK_SECRET`) is necessarily
/// different from the existing `STRIPE_WEBHOOK_SECRET` since each
/// registered endpoint gets its own.
async fn stripe_webhook(
    State(config): State<SellerConnectConfig>,
    headers: HeaderMap,
    body: String,
) -> StatusCode {
    let Some(signature) = headers
        .get("stripe-signature")
        .and_then(|v| v.to_str().ok())
    else {
        return StatusCode::BAD_REQUEST;
    };

    let gateway = StripeGateway::new(config.stripe_secret_key.clone());
    let event = match gateway.verify_webhook(&body, signature, &config.stripe_connect_webhook_secret) {
        Ok(event) => event,
        Err(error) => {
            tracing::warn!(%error, "stripe connect webhook verification failed");
            return StatusCode::BAD_REQUEST;
        }
    };

    if event.event_type == "account.application.deauthorized" {
        let Some(account_id) = event
            .data
            .get("object")
            .and_then(|object| object.get("id"))
            .and_then(|id| id.as_str())
        else {
            tracing::warn!("account.application.deauthorized event missing account id");
            return StatusCode::OK;
        };

        if let Err(error) = config
            .accounts
            .mark_restricted_by_external_id(SellerPaymentProvider::Stripe, account_id)
            .await
        {
            tracing::error!(%error, "failed to mark stripe account restricted");
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
    }

    StatusCode::OK
}

// ---- PayPal ------------------------------------------------------------

async fn paypal_start(
    State(config): State<SellerConnectConfig>,
    Extension(CurrentSeller(seller_id)): Extension<CurrentSeller>,
) -> Result<Json<serde_json::Value>, ConnectError> {
    let referral = config
        .paypal_gateway
        .create_partner_referral(
            &seller_id.to_string(),
            &config.paypal_partner_referral_return_url,
        )
        .await
        .map_err(|e| ConnectError(e.to_string()))?;

    Ok(Json(json!({ "action_url": referral.action_url })))
}

#[derive(Debug, Deserialize)]
struct PayPalReturnQuery {
    #[serde(rename = "trackingId")]
    tracking_id: Option<String>,
}

async fn paypal_return(
    State(config): State<SellerConnectConfig>,
    Query(query): Query<PayPalReturnQuery>,
) -> Response {
    let Some(tracking_id) = query.tracking_id else {
        return redirect_to(&config, "paypal", "invalid_request");
    };
    let Ok(seller_id) = Uuid::parse_str(&tracking_id) else {
        return redirect_to(&config, "paypal", "invalid_request");
    };

    match refresh_paypal_status(&config, seller_id, &tracking_id).await {
        Ok(true) => redirect_to(&config, "paypal", "connected"),
        Ok(false) => redirect_to(&config, "paypal", "pending"),
        Err(error) => {
            tracing::warn!(%error, "paypal merchant integration lookup failed");
            redirect_to(&config, "paypal", "exchange_failed")
        }
    }
}

/// Shared by both the return-url redirect and the onboarding webhook, since
/// either can arrive first (or the redirect can be lost entirely if the
/// seller's tab was closed mid-flow). Returns whether the account is now
/// confirmed ready to receive funds.
async fn refresh_paypal_status(
    config: &SellerConnectConfig,
    seller_id: Uuid,
    tracking_id: &str,
) -> Result<bool, String> {
    let status = config
        .paypal_gateway
        .get_merchant_integration_status(&config.paypal_partner_id, tracking_id)
        .await
        .map_err(|e| e.to_string())?;

    if !status.is_ready() {
        return Ok(false);
    }

    config
        .accounts
        .upsert_onboarded(seller_id, SellerPaymentProvider::Paypal, &status.merchant_id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(true)
}

async fn paypal_webhook(
    State(config): State<SellerConnectConfig>,
    headers: HeaderMap,
    body: String,
) -> StatusCode {
    let Some(webhook_headers) = extract_paypal_headers(&headers) else {
        return StatusCode::BAD_REQUEST;
    };

    let event = match config
        .paypal_gateway
        .verify_webhook(&webhook_headers, &body, &config.paypal_partner_webhook_id)
        .await
    {
        Ok(event) => event,
        Err(error) => {
            tracing::warn!(%error, "paypal partner webhook verification failed");
            return StatusCode::BAD_REQUEST;
        }
    };

    if event.event_type == "MERCHANT.ONBOARDING.COMPLETED" {
        let tracking_id = event
            .resource
            .get("tracking_id")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let merchant_id = event
            .resource
            .get("merchant_id")
            .and_then(|v| v.as_str())
            .map(str::to_string);

        if let (Some(tracking_id), Some(_)) = (tracking_id.clone(), merchant_id) {
            if let Ok(seller_id) = Uuid::parse_str(&tracking_id) {
                if let Err(error) = refresh_paypal_status(&config, seller_id, &tracking_id).await {
                    tracing::error!(%error, "failed to refresh paypal status from webhook");
                    return StatusCode::INTERNAL_SERVER_ERROR;
                }
            }
        }
    }

    StatusCode::OK
}

fn extract_paypal_headers(headers: &HeaderMap) -> Option<PayPalWebhookHeaders> {
    let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    Some(PayPalWebhookHeaders {
        transmission_id: get("paypal-transmission-id")?,
        transmission_time: get("paypal-transmission-time")?,
        cert_url: get("paypal-cert-url")?,
        auth_algo: get("paypal-auth-algo")?,
        transmission_sig: get("paypal-transmission-sig")?,
    })
}

// ---- shared helpers ------------------------------------------------------

/// Signs `seller_id` + an expiry + a nonce into a CSRF/correlation token for
/// the OAuth `state` param. No server-side nonce store: a replayed-but-
/// unexpired state only re-triggers the idempotent "upsert this seller's
/// connected account id" action, so there's no exploitable side effect from
/// skipping one -- see `db/sellers.sql` and the plan this shipped from for
/// the same reasoning applied elsewhere.
fn sign_state(secret: &str, seller_id: Uuid) -> String {
    let expires_at = unix_now() + STATE_TTL_SECONDS;
    let nonce = Uuid::new_v4();
    let payload = format!("{seller_id}|{expires_at}|{nonce}");
    let signature = hmac_sign(secret, payload.as_bytes());
    format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(payload.as_bytes()),
        URL_SAFE_NO_PAD.encode(signature)
    )
}

fn verify_state(secret: &str, state: &str) -> Option<Uuid> {
    let (payload_b64, signature_b64) = state.split_once('.')?;
    let payload_bytes = URL_SAFE_NO_PAD.decode(payload_b64).ok()?;
    let signature_bytes = URL_SAFE_NO_PAD.decode(signature_b64).ok()?;

    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(&payload_bytes);
    mac.verify_slice(&signature_bytes).ok()?;

    let payload_str = String::from_utf8(payload_bytes).ok()?;
    let mut parts = payload_str.split('|');
    let seller_id_str = parts.next()?;
    let expires_at: u64 = parts.next()?.parse().ok()?;
    if unix_now() > expires_at {
        return None;
    }
    Uuid::parse_str(seller_id_str).ok()
}

fn hmac_sign(secret: &str, payload: &[u8]) -> Vec<u8> {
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

fn redirect_to(config: &SellerConnectConfig, provider: &str, outcome: &str) -> Response {
    Redirect::to(&format!(
        "{}/seller/payments?provider={provider}&status={outcome}",
        config.frontend_redirect_base
    ))
    .into_response()
}

struct ConnectError(String);

impl IntoResponse for ConnectError {
    fn into_response(self) -> Response {
        tracing::warn!(error = %self.0, "seller connect request failed");
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": "failed to start the connect flow" })),
        )
            .into_response()
    }
}
