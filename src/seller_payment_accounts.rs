//! Storage for connected Stripe/PayPal accounts, and the composition root's
//! implementation of `product::PaymentAccountResolver` -- the only place
//! that knows how an `app_id` maps to a seller's connected accounts. The
//! product crate itself stays entirely ignorant of `sellers`/`apps`.

use chrono::Utc;
use product::{PaymentAccountResolver, PaymentRouting};
use serde::Serialize;
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum SellerPaymentAccountError {
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type)]
#[sqlx(type_name = "seller_payment_provider", rename_all = "snake_case")]
pub enum SellerPaymentProvider {
    Stripe,
    Paypal,
}

/// Mirrors `seller_payment_account_status` in `db/sellers.sql`. `Pending`
/// means onboarding started but isn't confirmed able to receive funds yet
/// -- see the module doc on why a completed OAuth/onboarding redirect alone
/// doesn't imply that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type)]
#[sqlx(type_name = "seller_payment_account_status", rename_all = "snake_case")]
pub enum SellerPaymentAccountStatus {
    Pending,
    Onboarded,
    Restricted,
}

#[derive(Clone)]
pub struct SellerPaymentAccountService {
    pool: PgPool,
}

impl SellerPaymentAccountService {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Record (or update) a seller's connected account. Called once the
    /// account is confirmed able to receive funds -- callers must have
    /// already checked that, this method doesn't re-check it.
    pub async fn upsert_onboarded(
        &self,
        seller_id: Uuid,
        provider: SellerPaymentProvider,
        external_account_id: &str,
    ) -> Result<(), SellerPaymentAccountError> {
        let now = Utc::now();
        sqlx::query(
            r#"
            INSERT INTO seller_payment_accounts (id, seller_id, provider, external_account_id, status, created_at, updated_at)
            VALUES ($1, $2, $3, $4, 'onboarded', $5, $5)
            ON CONFLICT (seller_id, provider)
            DO UPDATE SET external_account_id = $4, status = 'onboarded', updated_at = $5
            "#,
        )
        .bind(Uuid::new_v4())
        .bind(seller_id)
        .bind(provider)
        .bind(external_account_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Mark a connected account restricted -- e.g. Stripe's
    /// `account.application.deauthorized` webhook telling us the seller
    /// disconnected the platform, or PayPal consent being revoked. Keyed by
    /// `external_account_id` since that's what the provider's webhook
    /// carries, not our own `seller_id`.
    pub async fn mark_restricted_by_external_id(
        &self,
        provider: SellerPaymentProvider,
        external_account_id: &str,
    ) -> Result<(), SellerPaymentAccountError> {
        sqlx::query(
            r#"
            UPDATE seller_payment_accounts
            SET status = 'restricted', updated_at = $1
            WHERE provider = $2 AND external_account_id = $3
            "#,
        )
        .bind(Utc::now())
        .bind(provider)
        .bind(external_account_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// A seller's connection status for both providers -- what the
    /// dashboard's "Connect Stripe" / "Connect PayPal" page reads to show
    /// current state.
    pub async fn status_for_seller(
        &self,
        seller_id: Uuid,
    ) -> Result<Vec<(SellerPaymentProvider, SellerPaymentAccountStatus)>, SellerPaymentAccountError>
    {
        let rows: Vec<(SellerPaymentProvider, SellerPaymentAccountStatus)> = sqlx::query_as(
            "SELECT provider, status FROM seller_payment_accounts WHERE seller_id = $1",
        )
        .bind(seller_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    async fn onboarded_account_id(
        &self,
        seller_id: Uuid,
        provider: SellerPaymentProvider,
    ) -> Result<Option<String>, SellerPaymentAccountError> {
        let row: Option<(String,)> = sqlx::query_as(
            r#"
            SELECT external_account_id FROM seller_payment_accounts
            WHERE seller_id = $1 AND provider = $2 AND status = 'onboarded'
            "#,
        )
        .bind(seller_id)
        .bind(provider)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(id,)| id))
    }
}

/// The composition root's `PaymentAccountResolver`: resolves `app_id` to
/// its owning seller (if any) via `apps.owner_seller_id`, then to that
/// seller's connected accounts.
pub struct AppPaymentAccountResolver {
    pool: PgPool,
    accounts: SellerPaymentAccountService,
}

impl AppPaymentAccountResolver {
    pub fn new(pool: PgPool, accounts: SellerPaymentAccountService) -> Self {
        Self { pool, accounts }
    }
}

#[async_trait::async_trait]
impl PaymentAccountResolver for AppPaymentAccountResolver {
    async fn resolve(&self, app_id: Uuid) -> PaymentRouting {
        let owner: Result<Option<(Uuid,)>, sqlx::Error> =
            sqlx::query_as("SELECT owner_seller_id FROM apps WHERE id = $1 AND owner_seller_id IS NOT NULL")
                .bind(app_id)
                .fetch_optional(&self.pool)
                .await;

        let Ok(Some((seller_id,))) = owner else {
            return PaymentRouting::PlatformOnly;
        };

        let stripe_account_id = self
            .accounts
            .onboarded_account_id(seller_id, SellerPaymentProvider::Stripe)
            .await
            .unwrap_or(None);
        let paypal_merchant_id = self
            .accounts
            .onboarded_account_id(seller_id, SellerPaymentProvider::Paypal)
            .await
            .unwrap_or(None);

        PaymentRouting::Seller {
            stripe_account_id,
            paypal_merchant_id,
        }
    }
}
