//! Admin console endpoints for managing the app registry.
//!
//! Mounted behind the same admin auth as the rest of `/api/admin`, and
//! deliberately the only way an *integrator* app gets created: there is no
//! self-signup for that population. Seller-kind apps are the one exception
//! -- `SellerService::signup` (see `crate::sellers`) provisions one
//! automatically per seller, entirely outside this module; `list_apps`
//! below filters them out by default so they don't read as unreviewed
//! integrator apps.

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::apps::{AppKind, AppRegistryError, AppService, CreateAppRequest, UpdateAppRequest};

#[derive(Clone)]
struct AdminAppsState {
    apps: AppService,
    pool: PgPool,
}

pub fn routes(apps: AppService, pool: PgPool) -> Router {
    Router::new()
        .route("/admin/apps", get(list_apps).post(create_app))
        .route("/admin/apps/{id}", put(update_app))
        .route("/admin/apps/{id}/rotate-key", post(rotate_key))
        .route("/admin/webhook-deliveries", get(list_deliveries))
        .with_state(AdminAppsState { apps, pool })
}

#[derive(Debug, Deserialize)]
struct ListAppsQuery {
    /// Defaults to `integrator`: seller-provisioned rows (one per signup,
    /// see `crate::sellers`) are a different population from the
    /// deliberately-vetted apps this console exists to manage, and would
    /// otherwise drown them out. Pass `?kind=seller` or `?kind=all` to see
    /// the rest.
    kind: Option<String>,
}

async fn list_apps(
    State(state): State<AdminAppsState>,
    Query(query): Query<ListAppsQuery>,
) -> Result<Json<serde_json::Value>, AdminAppsError> {
    let kind_filter = match query.kind.as_deref() {
        Some("seller") => Some(AppKind::Seller),
        Some("all") => None,
        Some("integrator") | None => Some(AppKind::Integrator),
        Some(_) => Some(AppKind::Integrator),
    };
    let apps = state.apps.list(kind_filter).await?;
    Ok(Json(json!({
        "apps": apps,
        "count": apps.len(),
    })))
}

/// Returns the plaintext API key and webhook secret. This is the only
/// response that ever contains them -- they are not recoverable afterwards,
/// only replaceable via `rotate-key`.
async fn create_app(
    State(state): State<AdminAppsState>,
    Json(request): Json<CreateAppRequest>,
) -> Result<Json<serde_json::Value>, AdminAppsError> {
    let created = state.apps.create(request).await?;
    Ok(Json(serde_json::to_value(created).unwrap()))
}

async fn update_app(
    State(state): State<AdminAppsState>,
    Path(id): Path<Uuid>,
    Json(request): Json<UpdateAppRequest>,
) -> Result<Json<serde_json::Value>, AdminAppsError> {
    let app = state.apps.update(id, request).await?;
    Ok(Json(serde_json::to_value(app).unwrap()))
}

async fn rotate_key(
    State(state): State<AdminAppsState>,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AdminAppsError> {
    let rotated = state.apps.rotate_api_key(id).await?;
    Ok(Json(serde_json::to_value(rotated).unwrap()))
}

#[derive(Debug, Deserialize)]
struct ListDeliveriesQuery {
    app_id: Option<Uuid>,
    limit: Option<i64>,
}

/// Recent outbound webhook attempts, so an operator can see *why* an app
/// says it never received an event without reading the server logs.
async fn list_deliveries(
    State(state): State<AdminAppsState>,
    Query(query): Query<ListDeliveriesQuery>,
) -> Result<Json<serde_json::Value>, AdminAppsError> {
    let limit = query.limit.unwrap_or(100).clamp(1, 500);

    let rows: Vec<DeliveryRow> = match query.app_id {
        Some(app_id) => sqlx::query_as(
            r#"
            SELECT id, app_id, event_type, status::text, attempts, last_error, next_attempt_at, delivered_at, created_at
            FROM app_webhook_deliveries
            WHERE app_id = $1
            ORDER BY created_at DESC
            LIMIT $2
            "#,
        )
        .bind(app_id)
        .bind(limit)
        .fetch_all(&state.pool)
        .await
        .map_err(AppRegistryError::from)?,
        None => sqlx::query_as(
            r#"
            SELECT id, app_id, event_type, status::text, attempts, last_error, next_attempt_at, delivered_at, created_at
            FROM app_webhook_deliveries
            ORDER BY created_at DESC
            LIMIT $1
            "#,
        )
        .bind(limit)
        .fetch_all(&state.pool)
        .await
        .map_err(AppRegistryError::from)?,
    };

    Ok(Json(json!({
        "deliveries": rows,
        "count": rows.len(),
    })))
}

/// The `payload` column is deliberately not selected: it can be large and
/// the console only needs the delivery outcome.
#[derive(Debug, serde::Serialize, sqlx::FromRow)]
struct DeliveryRow {
    id: Uuid,
    app_id: Uuid,
    event_type: String,
    status: String,
    attempts: i32,
    last_error: Option<String>,
    next_attempt_at: chrono::DateTime<chrono::Utc>,
    delivered_at: Option<chrono::DateTime<chrono::Utc>>,
    created_at: chrono::DateTime<chrono::Utc>,
}

struct AdminAppsError(AppRegistryError);

impl From<AppRegistryError> for AdminAppsError {
    fn from(error: AppRegistryError) -> Self {
        Self(error)
    }
}

impl IntoResponse for AdminAppsError {
    fn into_response(self) -> Response {
        let (status, message) = match &self.0 {
            AppRegistryError::Database(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database error".to_string(),
            ),
            AppRegistryError::NotFound(_) => (StatusCode::NOT_FOUND, "App not found".to_string()),
            AppRegistryError::ImmutableDefaultApp | AppRegistryError::InvalidWebhookUrl => {
                (StatusCode::BAD_REQUEST, self.0.to_string())
            }
        };

        (status, Json(json!({ "error": message }))).into_response()
    }
}
