mod admin_apps;
mod admin_auth;
mod app_auth;
mod app_webhooks;
mod apps;

use std::sync::Arc;

use admin_auth::AdminAuthConfig;
use app_webhooks::AppWebhookDispatcher;
use apps::AppService;
use axum::{
    Extension, Router,
    http::{HeaderName, Method, StatusCode, header::AUTHORIZATION, header::CONTENT_TYPE},
    middleware,
    response::{IntoResponse, Response},
    routing::post,
};
use common::migration::DbMigration;
use common::{SQLConnector, start_http_server};
use paypal_payment::{PayPalGateway, PayPalHttpPresenter};
use product::migration::ProductMigration;
use product::{AppScope, DEFAULT_APP_ID, ProductHttpPresenter, ProductService};
use stripe_payment::migration::StripePaymentMigration;
use stripe_payment::{
    PaymentHttpPresenter, PaymentService, StripeGateway, StripeRecurringBillingGateway,
};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    // Without a subscriber every `tracing::error!` in the crates below is
    // discarded, which matters most for the outbound webhook worker: its
    // failures are asynchronous and have no request to report back on.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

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

    // Which app the bundled storefront at /store sells on behalf of. A
    // browser page can't hold a secret, so it can't present an API key —
    // instead it is scoped server-side to this one app. Defaults to the
    // seeded built-in storefront, which also owns every row created before
    // apps existed.
    let storefront_app_id = std::env::var("STOREFRONT_APP_ID")
        .ok()
        .map(|value| value.parse().expect("STOREFRONT_APP_ID must be a UUID"))
        .unwrap_or(DEFAULT_APP_ID);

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
    AppService::migrate(&pool)
        .await
        .expect("Failed to run app registry migration");

    let app_service = AppService::new(pool.clone());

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

    let mut product_service = ProductService::new(
        pool.clone(),
        StripeGateway::new(stripe_secret_key.clone()),
        StripeRecurringBillingGateway::new(stripe_secret_key),
        new_paypal_gateway(paypal_client_id, paypal_client_secret),
    );

    // This is what makes the payment system usable by an app that isn't
    // compiled into this binary: the product crate's in-process callbacks
    // become signed HTTP POSTs to whichever app owns the row.
    let dispatcher = Arc::new(AppWebhookDispatcher::new(pool.clone(), app_service.clone()));
    product_service.register_callback(dispatcher.clone());
    product_service.register_subscription_callback(dispatcher.clone());
    dispatcher.spawn_retry_worker();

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
        .merge(admin_apps::routes(app_service.clone(), pool.clone()))
        .route_layer(middleware::from_fn_with_state(
            admin_auth_config,
            admin_auth::require_admin_token,
        ));

    // The bundled storefront keeps its original unversioned paths and no
    // credential; it is scoped to a fixed app instead.
    let storefront_routes = product_http
        .app_routes()
        .layer(Extension(AppScope(storefront_app_id)));

    // What external apps integrate against. Same handlers as the storefront
    // routes, but the scope comes from the caller's API key, and catalog
    // management is only exposed here — never on the credential-less
    // storefront mount.
    let external_app_routes = Router::new()
        .merge(product_http.app_routes())
        .merge(product_http.app_catalog_routes())
        .route_layer(middleware::from_fn_with_state(
            app_service,
            app_auth::require_api_key,
        ));

    let api = stripe_http
        .routes()
        .merge(paypal_http.routes())
        .merge(storefront_routes)
        .merge(product_http.webhook_routes())
        .merge(protected_admin_routes)
        .merge(admin_login_routes)
        .nest("/v1", external_app_routes);

    let api = match cors_layer() {
        Some(cors) => api.layer(cors),
        None => api,
    };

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

/// Cross-origin access for browser-based integrations, off unless
/// `CORS_ALLOWED_ORIGINS` names the origins to trust (comma-separated).
///
/// Left opt-in rather than permissive-by-default because these endpoints
/// take money: an app's server-to-server integration needs no CORS at all,
/// and only a deployment that knowingly fronts a browser client should be
/// handing out cross-origin access.
fn cors_layer() -> Option<CorsLayer> {
    let origins = std::env::var("CORS_ALLOWED_ORIGINS").ok()?;
    let origins: Vec<_> = origins
        .split(',')
        .map(str::trim)
        .filter(|origin| !origin.is_empty())
        .map(|origin| {
            origin
                .parse()
                .expect("CORS_ALLOWED_ORIGINS entries must be valid origins")
        })
        .collect();

    if origins.is_empty() {
        return None;
    }

    Some(
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(origins))
            .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE])
            .allow_headers([
                CONTENT_TYPE,
                AUTHORIZATION,
                HeaderName::from_static(app_auth::API_KEY_HEADER),
            ]),
    )
}
