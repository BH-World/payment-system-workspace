//! Registry of the external apps allowed to use this payment system.
//!
//! An "app" is one integrating client: it authenticates with an API key,
//! owns its own slice of the product catalog, and only ever sees its own
//! purchases and subscriptions.
//!
//! Two populations share this table, distinguished by `kind`:
//! - `Integrator` apps (the original concept): admin-created only, no
//!   self-signup, share this deployment's own Stripe/PayPal credentials --
//!   funds settle to *our* accounts. An app is a tenant of the catalog and
//!   the reporting, not of the merchant account.
//! - `Seller` apps (added for self-service seller accounts, see
//!   `crate::sellers`): provisioned automatically by `SellerService` on
//!   signup, one per seller, purely so the seller's catalog can reuse the
//!   product crate's existing `AppScope` isolation. Never issued a real API
//!   key (see [`AppService::provision_seller_app`]) -- a seller
//!   authenticates with their own session token instead, never an API key,
//!   so there is nothing here for one to leak.
//!
//! Keys are stored only as a SHA-256 hash. The plaintext is returned exactly
//! once, at creation or rotation, and is unrecoverable afterwards.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use product::DEFAULT_APP_ID;
use rand::Rng;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

/// Name given to the seeded app that owns the built-in storefront and every
/// row that predates multi-tenancy.
const DEFAULT_APP_NAME: &str = "Built-in storefront";

/// Placeholder stored in `api_key_hash` for the built-in storefront, which
/// authenticates by being served from this deployment rather than by
/// presenting a key. Real hashes are 64 hex characters, so this can never be
/// matched by [`AppService::authenticate`] -- there is no key that unlocks
/// this row.
const NO_API_KEY: &str = "no-api-key";

#[derive(Debug, Error)]
pub enum AppRegistryError {
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("App not found: {0}")]
    NotFound(Uuid),
    #[error("The built-in storefront app cannot be modified")]
    ImmutableDefaultApp,
    #[error("Invalid webhook url: must be an absolute http(s) url")]
    InvalidWebhookUrl,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "app_status", rename_all = "snake_case")]
pub enum AppStatus {
    Active,
    Disabled,
}

/// Distinguishes admin-created integrator apps from apps auto-provisioned
/// for a self-service seller -- see the module doc comment.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "app_kind", rename_all = "snake_case")]
pub enum AppKind {
    Integrator,
    Seller,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct App {
    pub id: Uuid,
    pub name: String,
    /// First few characters of the key, kept so the console can show which
    /// key an app holds without being able to reveal it.
    pub api_key_prefix: String,
    pub webhook_url: Option<String>,
    pub status: AppStatus,
    pub kind: AppKind,
    /// Set only for `kind = Seller` -- which seller this catalog belongs to.
    pub owner_seller_id: Option<Uuid>,
    /// Public storefront URL segment (`/store/{slug}`). Set only for
    /// `kind = Seller`.
    pub slug: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// An app plus its one-time plaintext secrets. Returned only from creation
/// and key rotation.
#[derive(Debug, Clone, Serialize)]
pub struct AppWithSecrets {
    #[serde(flatten)]
    pub app: App,
    pub api_key: String,
    pub webhook_secret: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateAppRequest {
    pub name: String,
    pub webhook_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateAppRequest {
    pub name: Option<String>,
    /// Three-state on purpose: an absent field leaves the url untouched,
    /// an explicit `null` clears it, and a string sets it. A plain
    /// `Option<String>` couldn't distinguish "don't touch" from "clear".
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub webhook_url: Option<Option<String>>,
    pub status: Option<AppStatus>,
}

#[derive(Clone)]
pub struct AppService {
    pool: PgPool,
}

impl AppService {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Create the app registry tables and seed the built-in storefront app.
    ///
    /// Seeding matters for more than tidiness: `db/schema.sql` in the
    /// product crate backfills every pre-existing product, purchase and
    /// subscription onto [`DEFAULT_APP_ID`], so without this row the admin
    /// console would show historical rows belonging to an app that doesn't
    /// exist.
    pub async fn migrate(pool: &PgPool) -> Result<(), String> {
        sqlx::raw_sql(include_str!("../db/apps.sql"))
            .execute(pool)
            .await
            .map_err(|e| format!("Failed to initialize app registry schema: {e}"))?;

        let now = Utc::now();
        sqlx::query(
            r#"
            INSERT INTO apps (id, name, api_key_hash, api_key_prefix, webhook_url, webhook_secret, status, created_at, updated_at)
            VALUES ($1, $2, $3, $4, NULL, $5, 'active', $6, $6)
            ON CONFLICT (id) DO NOTHING
            "#,
        )
        .bind(DEFAULT_APP_ID)
        .bind(DEFAULT_APP_NAME)
        .bind(NO_API_KEY)
        .bind(NO_API_KEY)
        .bind(generate_secret("whsec_"))
        .bind(now)
        .execute(pool)
        .await
        .map_err(|e| format!("Failed to seed the built-in storefront app: {e}"))?;

        Ok(())
    }

    /// Resolve a presented API key to its app.
    ///
    /// Returns `None` for an unknown key *and* for a disabled app, so
    /// revoking access needs no key rotation. The lookup is by hash, so a
    /// database leak doesn't yield usable keys.
    const APP_COLUMNS: &'static str =
        "id, name, api_key_prefix, webhook_url, status, kind, owner_seller_id, slug, created_at, updated_at";

    pub async fn authenticate(&self, api_key: &str) -> Result<Option<App>, AppRegistryError> {
        let sql = format!(
            "SELECT {} FROM apps WHERE api_key_hash = $1 AND status = 'active'",
            Self::APP_COLUMNS
        );
        let app = sqlx::query_as::<_, App>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(hash_api_key(api_key))
            .fetch_optional(&self.pool)
            .await?;

        Ok(app)
    }

    /// Lists apps, optionally restricted to one `kind`. The admin console
    /// defaults to `Some(AppKind::Integrator)` so seller-provisioned rows
    /// (one per signup) don't drown out the deliberately-vetted integrator
    /// population it exists to manage -- see the module doc comment.
    pub async fn list(&self, kind: Option<AppKind>) -> Result<Vec<App>, AppRegistryError> {
        let sql = format!(
            "SELECT {} FROM apps{} ORDER BY created_at ASC",
            Self::APP_COLUMNS,
            if kind.is_some() { " WHERE kind = $1" } else { "" },
        );
        let mut statement = sqlx::query_as::<_, App>(sqlx::AssertSqlSafe(sql.as_str()));
        if let Some(kind) = kind {
            statement = statement.bind(kind);
        }

        let apps = statement.fetch_all(&self.pool).await?;

        Ok(apps)
    }

    pub async fn get(&self, app_id: Uuid) -> Result<App, AppRegistryError> {
        let sql = format!("SELECT {} FROM apps WHERE id = $1", Self::APP_COLUMNS);
        sqlx::query_as::<_, App>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(app_id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(AppRegistryError::NotFound(app_id))
    }

    /// Where a delivery worker gets the signing key. Kept off [`App`] so the
    /// secret can't be leaked by an endpoint that happens to serialize one.
    pub async fn webhook_secret(&self, app_id: Uuid) -> Result<Option<String>, AppRegistryError> {
        let secret: Option<(String,)> =
            sqlx::query_as("SELECT webhook_secret FROM apps WHERE id = $1")
                .bind(app_id)
                .fetch_optional(&self.pool)
                .await?;

        Ok(secret.map(|row| row.0))
    }

    pub async fn create(
        &self,
        request: CreateAppRequest,
    ) -> Result<AppWithSecrets, AppRegistryError> {
        if let Some(url) = request.webhook_url.as_deref() {
            validate_webhook_url(url)?;
        }

        let app_id = Uuid::new_v4();
        let now = Utc::now();
        let api_key = generate_secret("psk_");
        let webhook_secret = generate_secret("whsec_");

        sqlx::query(
            r#"
            INSERT INTO apps (id, name, api_key_hash, api_key_prefix, webhook_url, webhook_secret, status, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, 'active', $7, $7)
            "#,
        )
        .bind(app_id)
        .bind(&request.name)
        .bind(hash_api_key(&api_key))
        .bind(key_prefix(&api_key))
        .bind(request.webhook_url.as_deref())
        .bind(&webhook_secret)
        .bind(now)
        .execute(&self.pool)
        .await?;

        Ok(AppWithSecrets {
            app: self.get(app_id).await?,
            api_key,
            webhook_secret,
        })
    }

    /// Provision the catalog-scope app for a newly signed-up seller.
    ///
    /// Deliberately NOT a thin wrapper around [`Self::create`]: that method
    /// always issues a real, usable `psk_...` API key, which would silently
    /// grant every seller full `/api/v1/*` integrator access and the
    /// ability to register an arbitrary webhook URL -- neither of which a
    /// seller signup should get for free. `api_key_hash`/`api_key_prefix`
    /// get a per-row placeholder (unique so the `UNIQUE INDEX` on
    /// `api_key_hash` doesn't collide across sellers, but never a valid
    /// 64-hex-char SHA-256 digest so [`Self::authenticate`] can never match
    /// it) -- the same trick [`Self::migrate`] uses for the built-in
    /// storefront app, which likewise has no key of its own.
    pub async fn provision_seller_app(
        &self,
        seller_id: Uuid,
        name: &str,
        slug: &str,
    ) -> Result<App, AppRegistryError> {
        let app_id = Uuid::new_v4();
        let now = Utc::now();
        let no_api_key_placeholder = format!("no-api-key:{app_id}");

        sqlx::query(
            r#"
            INSERT INTO apps (id, name, api_key_hash, api_key_prefix, webhook_url, webhook_secret, status, kind, owner_seller_id, slug, created_at, updated_at)
            VALUES ($1, $2, $3, $4, NULL, $5, 'active', 'seller', $6, $7, $8, $8)
            "#,
        )
        .bind(app_id)
        .bind(name)
        .bind(&no_api_key_placeholder)
        .bind(&no_api_key_placeholder)
        .bind(generate_secret("whsec_"))
        .bind(seller_id)
        .bind(slug)
        .bind(now)
        .execute(&self.pool)
        .await?;

        self.get(app_id).await
    }

    pub async fn update(
        &self,
        app_id: Uuid,
        request: UpdateAppRequest,
    ) -> Result<App, AppRegistryError> {
        let mut app = self.get(app_id).await?;

        if let Some(name) = request.name {
            app.name = name;
        }
        if let Some(webhook_url) = request.webhook_url {
            if let Some(url) = webhook_url.as_deref() {
                validate_webhook_url(url)?;
            }
            app.webhook_url = webhook_url;
        }
        if let Some(status) = request.status {
            // Disabling the storefront app would break the first-party
            // store with no way back through the console, since it has no
            // API key to re-authenticate with.
            if app_id == DEFAULT_APP_ID && status == AppStatus::Disabled {
                return Err(AppRegistryError::ImmutableDefaultApp);
            }
            app.status = status;
        }
        app.updated_at = Utc::now();

        sqlx::query(
            r#"
            UPDATE apps
            SET name = $1, webhook_url = $2, status = $3, updated_at = $4
            WHERE id = $5
            "#,
        )
        .bind(&app.name)
        .bind(app.webhook_url.as_deref())
        .bind(app.status)
        .bind(app.updated_at)
        .bind(app_id)
        .execute(&self.pool)
        .await?;

        Ok(app)
    }

    /// Issue a fresh API key, invalidating the previous one immediately.
    pub async fn rotate_api_key(&self, app_id: Uuid) -> Result<AppWithSecrets, AppRegistryError> {
        if app_id == DEFAULT_APP_ID {
            return Err(AppRegistryError::ImmutableDefaultApp);
        }

        let api_key = generate_secret("psk_");
        let result = sqlx::query(
            r#"
            UPDATE apps
            SET api_key_hash = $1, api_key_prefix = $2, updated_at = $3
            WHERE id = $4
            "#,
        )
        .bind(hash_api_key(&api_key))
        .bind(key_prefix(&api_key))
        .bind(Utc::now())
        .bind(app_id)
        .execute(&self.pool)
        .await?;

        if result.rows_affected() == 0 {
            return Err(AppRegistryError::NotFound(app_id));
        }

        // The webhook secret is deliberately left alone: rotating a leaked
        // API key shouldn't also break signature verification on the app's
        // webhook endpoint.
        let webhook_secret = self
            .webhook_secret(app_id)
            .await?
            .ok_or(AppRegistryError::NotFound(app_id))?;

        Ok(AppWithSecrets {
            app: self.get(app_id).await?,
            api_key,
            webhook_secret,
        })
    }
}

/// `psk_`/`whsec_` prefixed, 256 bits of entropy, URL-safe.
fn generate_secret(prefix: &str) -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(bytes))
}

/// Plain SHA-256, unsalted and un-stretched. Correct here precisely because
/// these are not passwords: a 256-bit random key has no guessable structure
/// for a dictionary or brute-force attack to exploit, and the lookup has to
/// be a single indexed query on every authenticated request.
fn hash_api_key(api_key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(api_key.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn key_prefix(api_key: &str) -> String {
    api_key.chars().take(12).collect()
}

fn deserialize_double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

fn validate_webhook_url(url: &str) -> Result<(), AppRegistryError> {
    if url.starts_with("https://") || url.starts_with("http://") {
        Ok(())
    } else {
        Err(AppRegistryError::InvalidWebhookUrl)
    }
}
