mod admin_auth;

use std::sync::Arc;

use admin_auth::AdminAuthConfig;
use axum::{
    Router,
    http::StatusCode,
    middleware,
    response::{IntoResponse, Response},
    routing::post,
};
use common::migration::DbMigration;
use common::{SQLConnector, start_http_server};
use paypal_payment::{PayPalGateway, PayPalHttpPresenter};
use product::migration::ProductMigration;
use product::{ProductHttpPresenter, ProductService};
use stripe_payment::migration::StripePaymentMigration;
use stripe_payment::{
    PaymentHttpPresenter, PaymentService, StripeGateway, StripeRecurringBillingGateway,
};
use tower_http::services::{ServeDir, ServeFile};

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    let database_url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
    let port = std::env::var("PORT").unwrap_or_else(|_| "8080".to_string());
    let address = format!("0.0.0.0:{}", port);
    let stripe_secret_key =
        std::env::var("STRIPE_SECRET_KEY").expect("STRIPE_SECRET_KEY must be set");
    let stripe_webhook_secret =
        std::env::var("STRIPE_WEBHOOK_SECRET").expect("STRIPE_WEBHOOK_SECRET must be set");
    let paypal_client_id =
        std::env::var("PAYPAL_CLIENT_ID").expect("PAYPAL_CLIENT_ID must be set");
    let paypal_client_secret =
        std::env::var("PAYPAL_CLIENT_SECRET").expect("PAYPAL_CLIENT_SECRET must be set");
    let paypal_webhook_id =
        std::env::var("PAYPAL_WEBHOOK_ID").expect("PAYPAL_WEBHOOK_ID must be set");
    // PayPalGateway defaults to the Sandbox API; set PAYPAL_LIVE_MODE=true to
    // point it at live PayPal once real (non-sandbox) credentials and a live
    // webhook are configured.
    let paypal_live_mode = std::env::var("PAYPAL_LIVE_MODE")
        .map(|v| v == "true")
        .unwrap_or(false);
    let admin_username = std::env::var("ADMIN_USERNAME").expect("ADMIN_USERNAME must be set");
    let admin_password = std::env::var("ADMIN_PASSWORD").expect("ADMIN_PASSWORD must be set");
    let admin_token_secret =
        std::env::var("ADMIN_TOKEN_SECRET").expect("ADMIN_TOKEN_SECRET must be set");

    let connector = SQLConnector::connect(&database_url)
        .await
        .expect("Failed to connect to the database");
    let pool = connector.pool().clone();

    StripePaymentMigration
        .migrate(&connector)
        .await
        .expect("Failed to run stripe-payment migration");
    ProductMigration
        .migrate(&connector)
        .await
        .expect("Failed to run product migration");

    // stripe-payment and paypal-payment's own presenters stay mounted as
    // standalone, independently-testable surfaces (see their READMEs) — the
    // product/admin purchase flow below does not depend on them.
    let stripe_service = PaymentService::new(pool.clone(), stripe_secret_key.clone());
    let stripe_http =
        PaymentHttpPresenter::new(Arc::new(stripe_service), stripe_webhook_secret.clone());

    let new_paypal_gateway = |client_id: String, client_secret: String| {
        let gateway = PayPalGateway::new(client_id, client_secret);
        if paypal_live_mode {
            gateway.with_base_url("https://api-m.paypal.com".to_string())
        } else {
            gateway
        }
    };

    let paypal_standalone_gateway =
        new_paypal_gateway(paypal_client_id.clone(), paypal_client_secret.clone());
    let paypal_http =
        PayPalHttpPresenter::new(Arc::new(paypal_standalone_gateway), paypal_webhook_id.clone());

    let product_service = ProductService::new(
        pool,
        StripeGateway::new(stripe_secret_key.clone()),
        StripeRecurringBillingGateway::new(stripe_secret_key),
        new_paypal_gateway(paypal_client_id, paypal_client_secret),
    );
    let product_http = ProductHttpPresenter::new(
        Arc::new(product_service),
        stripe_webhook_secret,
        paypal_webhook_id,
    );

    let admin_auth_config = AdminAuthConfig {
        username: admin_username,
        password: admin_password,
        token_secret: admin_token_secret,
    };

    let admin_login_routes = Router::new()
        .route("/admin/login", post(admin_auth::login))
        .with_state(admin_auth_config.clone());

    let protected_admin_routes = product_http
        .admin_routes()
        .route_layer(middleware::from_fn_with_state(
            admin_auth_config,
            admin_auth::require_admin_token,
        ));

    let api = stripe_http
        .routes()
        .merge(paypal_http.routes())
        .merge(product_http.public_routes())
        .merge(product_http.webhook_routes())
        .merge(protected_admin_routes)
        .merge(admin_login_routes);

    // Everything outside /api is the built admin SPA, so its own
    // client-side routes (e.g. /products, /login) never collide with the
    // JSON API of the same name.
    let spa = ServeDir::new("front/admin/dist")
        .not_found_service(ServeFile::new("front/admin/dist/index.html"));
    // ServeDir::not_found_service serves index.html's *body* correctly but
    // still reports the 404 status from the failed lookup that triggered it
    // — a client-side route like /products or a hard refresh on one would
    // otherwise come back as an HTTP 404 (breaking crawlers, uptime checks,
    // and any fetch().ok check) despite rendering fine in a browser. Every
    // path reaching this fallback is a legitimate SPA route, so 200 is
    // always the correct status here.
    let spa = tower::service_fn(move |req| {
        let mut spa = spa.clone();
        async move {
            let response = tower::Service::call(&mut spa, req).await?;
            let mut response: Response = response.into_response();
            if response.status() == StatusCode::NOT_FOUND {
                *response.status_mut() = StatusCode::OK;
            }
            Ok::<_, std::convert::Infallible>(response)
        }
    });

    let app = Router::new().nest("/api", api).fallback_service(spa);

    start_http_server(app, address)
        .await
        .expect("Failed to start HTTP server");
}
