//! Public per-seller storefront: `/store/{slug}` resolves to that seller's
//! `AppScope` dynamically, instead of the fixed env-var-configured scope the
//! bundled `/store` mount in `main.rs` uses.
//!
//! **Security-critical**: [`routes`] must only ever be called with
//! `product_http.app_routes()` (read/purchase/subscribe) -- never
//! `app_catalog_routes()` (create/update/delete). This endpoint is
//! unauthenticated by design (a storefront has to be reachable by anonymous
//! buyers), so wrapping a catalog-write route here would let any visitor
//! who knows or guesses a seller's storefront slug edit or delete that
//! seller's products. This mirrors, for a dynamic slug, the same
//! read-only/write-routes separation `main.rs` already maintains between
//! its fixed-app storefront mount and `/v1`'s `external_app_routes`.

use std::collections::HashMap;

use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use product::AppScope;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Clone)]
pub struct SlugResolver {
    pool: PgPool,
}

impl SlugResolver {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn resolve(&self, slug: &str) -> Option<Uuid> {
        let row: Option<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM apps WHERE slug = $1 AND status = 'active' AND kind = 'seller'",
        )
        .bind(slug)
        .fetch_optional(&self.pool)
        .await
        .ok()?;
        row.map(|(id,)| id)
    }
}

/// See the module doc comment -- `app_routes` must be
/// `product_http.app_routes()` and nothing else.
pub fn routes(app_routes: Router, resolver: SlugResolver) -> Router {
    Router::new()
        .nest("/store/{slug}", app_routes)
        .route_layer(middleware::from_fn_with_state(resolver, resolve_scope))
}

async fn resolve_scope(
    State(resolver): State<SlugResolver>,
    Path(params): Path<HashMap<String, String>>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let Some(slug) = params.get("slug") else {
        return not_found();
    };

    match resolver.resolve(slug).await {
        Some(app_id) => {
            request.extensions_mut().insert(AppScope(app_id));
            next.run(request).await
        }
        None => not_found(),
    }
}

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": "storefront not found" })),
    )
        .into_response()
}
