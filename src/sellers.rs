//! Self-service seller accounts.
//!
//! A seller is a real end user who signs up, connects their own
//! Stripe/PayPal account (see `crate::seller_connect` and
//! `crate::seller_payment_accounts`), and sells through their own product
//! catalog. Deliberately not named "users" -- the product crate already has
//! an unrelated `user_id` column on purchases (an opaque, per-app buyer id
//! chosen by integrating apps, not a real account) and reusing that name
//! here would collide with it.
//!
//! A seller is modeled as a human-authenticated variant of an `app`
//! (`crate::apps`): signup provisions a linked `apps` row via
//! [`crate::apps::AppService::provision_seller_app`] so the seller's
//! catalog reuses the product crate's existing `AppScope` isolation for
//! free -- see `crate::seller_auth` for how a session token resolves to
//! that app's scope.

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng};
use argon2::Argon2;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use crate::apps::{App, AppRegistryError, AppService};

#[derive(Debug, Error)]
pub enum SellerError {
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("App registry error: {0}")]
    AppRegistry(#[from] AppRegistryError),
    #[error("An account with this email already exists")]
    EmailTaken,
    #[error("Seller not found: {0}")]
    NotFound(Uuid),
    #[error("Password hashing failed: {0}")]
    Hashing(String),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "seller_status", rename_all = "snake_case")]
pub enum SellerStatus {
    Active,
    Disabled,
}

/// A seller's public profile. Never carries `password_hash` -- that only
/// ever exists inside [`SellerService::authenticate`], read via its own
/// narrower query, so it can't accidentally leak through a handler that
/// serializes this struct.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Seller {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub status: SellerStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct SignupRequest {
    pub email: String,
    pub password: String,
    pub display_name: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

const SELLER_COLUMNS: &str = "id, email, display_name, status, created_at, updated_at";

#[derive(Clone)]
pub struct SellerService {
    pool: PgPool,
    apps: AppService,
}

impl SellerService {
    pub fn new(pool: PgPool, apps: AppService) -> Self {
        Self { pool, apps }
    }

    /// Create the sellers/seller_payment_accounts tables and extend `apps`
    /// with the seller-linkage columns. Must run after
    /// [`AppService::migrate`] -- `db/sellers.sql`'s `ALTER TABLE apps`
    /// statements reference `sellers(id)` and assume the base table
    /// already exists.
    pub async fn migrate(pool: &PgPool) -> Result<(), String> {
        sqlx::raw_sql(include_str!("../db/sellers.sql"))
            .execute(pool)
            .await
            .map_err(|e| format!("Failed to initialize seller schema: {e}"))?;
        Ok(())
    }

    /// Create a seller account and its linked catalog app in one call.
    /// Rejects a duplicate email up front rather than relying solely on the
    /// database's unique index, so the error is a clean [`SellerError::EmailTaken`]
    /// instead of a raw constraint-violation `sqlx::Error`.
    pub async fn signup(&self, request: SignupRequest) -> Result<(Seller, App), SellerError> {
        let email = normalize_email(&request.email);
        if self.find_by_email(&email).await?.is_some() {
            return Err(SellerError::EmailTaken);
        }

        let password_hash = hash_password(&request.password)?;
        let seller_id = Uuid::new_v4();
        let now = Utc::now();

        sqlx::query(
            r#"
            INSERT INTO sellers (id, email, password_hash, display_name, status, created_at, updated_at)
            VALUES ($1, $2, $3, $4, 'active', $5, $5)
            "#,
        )
        .bind(seller_id)
        .bind(&email)
        .bind(&password_hash)
        .bind(&request.display_name)
        .bind(now)
        .execute(&self.pool)
        .await?;

        let slug = unique_slug(&request.display_name);
        let app = self
            .apps
            .provision_seller_app(seller_id, &request.display_name, &slug)
            .await?;

        Ok((self.get(seller_id).await?, app))
    }

    /// Verify a login attempt. `Ok(None)` covers both an unknown email and a
    /// wrong password -- never distinguish the two in a response, so an
    /// attacker can't use this endpoint to enumerate registered emails.
    pub async fn authenticate(
        &self,
        email: &str,
        password: &str,
    ) -> Result<Option<Seller>, SellerError> {
        let email = normalize_email(email);
        let row: Option<(Uuid, String, SellerStatus)> = sqlx::query_as(
            "SELECT id, password_hash, status FROM sellers WHERE LOWER(email) = LOWER($1)",
        )
        .bind(&email)
        .fetch_optional(&self.pool)
        .await?;

        let Some((seller_id, password_hash, status)) = row else {
            return Ok(None);
        };
        if status != SellerStatus::Active {
            return Ok(None);
        }
        if !verify_password(&password_hash, password) {
            return Ok(None);
        }

        Ok(Some(self.get(seller_id).await?))
    }

    pub async fn get(&self, seller_id: Uuid) -> Result<Seller, SellerError> {
        let sql = format!("SELECT {SELLER_COLUMNS} FROM sellers WHERE id = $1");
        sqlx::query_as::<_, Seller>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(seller_id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(SellerError::NotFound(seller_id))
    }

    async fn find_by_email(&self, email: &str) -> Result<Option<Seller>, SellerError> {
        let sql = format!("SELECT {SELLER_COLUMNS} FROM sellers WHERE LOWER(email) = LOWER($1)");
        let seller = sqlx::query_as::<_, Seller>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(email)
            .fetch_optional(&self.pool)
            .await?;
        Ok(seller)
    }

    /// Resolve the `app_id` of a seller's own catalog -- what
    /// `seller_auth::require_seller_session` inserts as the request's
    /// `AppScope`.
    pub async fn app_id_for(&self, seller_id: Uuid) -> Result<Uuid, SellerError> {
        let row: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM apps WHERE owner_seller_id = $1")
                .bind(seller_id)
                .fetch_optional(&self.pool)
                .await?;
        row.map(|(id,)| id).ok_or(SellerError::NotFound(seller_id))
    }
}

fn normalize_email(email: &str) -> String {
    email.trim().to_string()
}

fn hash_password(password: &str) -> Result<String, SellerError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|e| SellerError::Hashing(e.to_string()))
}

fn verify_password(password_hash: &str, password: &str) -> bool {
    let Ok(parsed_hash) = PasswordHash::new(password_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed_hash)
        .is_ok()
}

/// A URL-safe slug derived from the seller's display name plus a short
/// random suffix -- the suffix alone (not a retry-on-collision loop) is
/// what keeps this unique against the `UNIQUE INDEX` on `apps.slug`: with
/// 32 bits of entropy a same-name collision is astronomically unlikely, so
/// a loop would only ever protect against an adversarial name deliberately
/// chosen to collide, which gains an attacker nothing since slugs are
/// public identifiers, not secrets.
fn unique_slug(display_name: &str) -> String {
    let base: String = display_name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let base = base
        .split('-')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let base = if base.is_empty() {
        "seller".to_string()
    } else {
        base
    };
    let suffix = Uuid::new_v4().simple().to_string();
    format!("{base}-{}", &suffix[..8])
}
