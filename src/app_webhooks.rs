//! Outbound webhooks: how an integrating app learns that something happened.
//!
//! The product crate exposes `PurchaseCallback`/`SubscriptionCallback` as
//! in-process trait objects. This is the implementation that turns those
//! into signed HTTP POSTs to the app that owns the row, which is what makes
//! the payment system usable by a client that isn't compiled into this
//! binary.
//!
//! Delivery is queue-backed rather than fire-and-forget: an event is written
//! to `app_webhook_deliveries` *before* any HTTP is attempted, so a receiver
//! that is down (or a crash of this process mid-send) results in a retry
//! rather than a payment the app never hears about. Apps should still treat
//! the polling endpoints as the source of truth and webhooks as a
//! notification -- at-least-once delivery means duplicates are possible, and
//! receivers must be idempotent on `event.id`.

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, Mac};
use product::{
    PurchaseCallback, PurchaseCallbackContext, PurchaseStatusChangeContext, SubscriptionCallback,
    SubscriptionCallbackContext,
};
use serde_json::json;
use sha2::Sha256;
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

use crate::apps::AppService;

type HmacSha256 = Hmac<Sha256>;

/// Give up after this many failed attempts. With the backoff below that
/// spans a bit over half an hour, which covers a receiver restart without
/// letting a permanently-dead endpoint accumulate work forever.
const MAX_ATTEMPTS: i32 = 6;

/// First retry delay; doubles per attempt (30s, 1m, 2m, 4m, 8m, 16m).
const BASE_RETRY_DELAY_SECONDS: i64 = 30;

const REQUEST_TIMEOUT_SECONDS: u64 = 10;

/// How often the background worker sweeps for due retries.
const SWEEP_INTERVAL_SECONDS: u64 = 30;

pub struct AppWebhookDispatcher {
    pool: PgPool,
    apps: AppService,
    client: reqwest::Client,
}

impl AppWebhookDispatcher {
    pub fn new(pool: PgPool, apps: AppService) -> Self {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECONDS))
            .build()
            .expect("reqwest client builds with a timeout set");

        Self { pool, apps, client }
    }

    /// Runs the retry sweep until the process exits. Only handles rows a
    /// previous attempt left `pending`; the first attempt happens inline in
    /// [`Self::enqueue`] so a healthy receiver is notified immediately.
    pub fn spawn_retry_worker(self: Arc<Self>) {
        tokio::spawn(async move {
            let mut ticker =
                tokio::time::interval(std::time::Duration::from_secs(SWEEP_INTERVAL_SECONDS));
            loop {
                ticker.tick().await;
                if let Err(error) = self.deliver_due().await {
                    tracing::error!(%error, "webhook retry sweep failed");
                }
            }
        });
    }

    /// Queue an event for an app and attempt it once, immediately.
    ///
    /// Apps with no webhook url configured are skipped outright rather than
    /// queued and failed -- not every integration wants push delivery, and
    /// the polling endpoints stay available regardless.
    async fn enqueue(&self, app_id: Uuid, event_type: &str, data: serde_json::Value) {
        let has_endpoint = match self.apps.get(app_id).await {
            Ok(app) => app.webhook_url.is_some(),
            Err(error) => {
                tracing::error!(%error, %app_id, "could not load app for webhook delivery");
                return;
            }
        };
        if !has_endpoint {
            return;
        }

        let delivery_id = Uuid::new_v4();
        let now = Utc::now();
        let payload = json!({
            "id": delivery_id,
            "type": event_type,
            "created_at": now,
            "data": data,
        });

        let insert = sqlx::query(
            r#"
            INSERT INTO app_webhook_deliveries (id, app_id, event_type, payload, status, attempts, next_attempt_at, created_at, updated_at)
            VALUES ($1, $2, $3, $4, 'pending', 0, $5, $5, $5)
            "#,
        )
        .bind(delivery_id)
        .bind(app_id)
        .bind(event_type)
        .bind(&payload)
        .bind(now)
        .execute(&self.pool)
        .await;

        if let Err(error) = insert {
            tracing::error!(%error, %app_id, event_type, "could not queue webhook delivery");
            return;
        }

        self.attempt(delivery_id, app_id, payload, 0).await;
    }

    /// Claim and retry every delivery whose backoff has elapsed.
    async fn deliver_due(&self) -> Result<(), sqlx::Error> {
        let due: Vec<(Uuid, Uuid, serde_json::Value, i32)> = sqlx::query_as(
            r#"
            SELECT id, app_id, payload, attempts
            FROM app_webhook_deliveries
            WHERE status = 'pending' AND next_attempt_at <= $1
            ORDER BY next_attempt_at ASC
            LIMIT 100
            "#,
        )
        .bind(Utc::now())
        .fetch_all(&self.pool)
        .await?;

        for (delivery_id, app_id, payload, attempts) in due {
            self.attempt(delivery_id, app_id, payload, attempts).await;
        }

        Ok(())
    }

    /// One delivery attempt, recording the outcome either way.
    async fn attempt(
        &self,
        delivery_id: Uuid,
        app_id: Uuid,
        payload: serde_json::Value,
        previous_attempts: i32,
    ) {
        let attempts = previous_attempts + 1;

        let (url, secret) = match self.delivery_target(app_id).await {
            Ok(Some(target)) => target,
            Ok(None) => {
                // The app was deleted, or had its url cleared after the
                // event was queued. Nothing to deliver to, ever.
                self.mark_failed(delivery_id, attempts, "app has no webhook url")
                    .await;
                return;
            }
            Err(error) => {
                tracing::error!(%error, %app_id, "could not load webhook target");
                self.schedule_retry(delivery_id, attempts, &error.to_string())
                    .await;
                return;
            }
        };

        let body = payload.to_string();
        let timestamp = Utc::now().timestamp();
        let signature = sign(&secret, timestamp, &body);

        let response = self
            .client
            .post(&url)
            .header("content-type", "application/json")
            .header("x-payment-signature", format!("t={timestamp},v1={signature}"))
            .header("x-payment-delivery-id", delivery_id.to_string())
            .body(body)
            .send()
            .await;

        match response {
            Ok(response) if response.status().is_success() => {
                self.mark_delivered(delivery_id, attempts).await;
            }
            Ok(response) => {
                let status = response.status();
                let reason = format!("receiver responded {status}");
                // 4xx other than 408/429 means the receiver understood us
                // and refused; retrying an unchanged body won't help.
                if status.is_client_error()
                    && status.as_u16() != 408
                    && status.as_u16() != 429
                {
                    self.mark_failed(delivery_id, attempts, &reason).await;
                } else {
                    self.schedule_retry(delivery_id, attempts, &reason).await;
                }
            }
            Err(error) => {
                self.schedule_retry(delivery_id, attempts, &error.to_string())
                    .await;
            }
        }
    }

    async fn delivery_target(
        &self,
        app_id: Uuid,
    ) -> Result<Option<(String, String)>, crate::apps::AppRegistryError> {
        let app = self.apps.get(app_id).await?;
        let Some(url) = app.webhook_url else {
            return Ok(None);
        };
        let Some(secret) = self.apps.webhook_secret(app_id).await? else {
            return Ok(None);
        };

        Ok(Some((url, secret)))
    }

    async fn mark_delivered(&self, delivery_id: Uuid, attempts: i32) {
        let now = Utc::now();
        let result = sqlx::query(
            r#"
            UPDATE app_webhook_deliveries
            SET status = 'delivered', attempts = $1, delivered_at = $2, last_error = NULL, updated_at = $2
            WHERE id = $3
            "#,
        )
        .bind(attempts)
        .bind(now)
        .bind(delivery_id)
        .execute(&self.pool)
        .await;

        if let Err(error) = result {
            tracing::error!(%error, %delivery_id, "could not record webhook delivery");
        }
    }

    async fn mark_failed(&self, delivery_id: Uuid, attempts: i32, reason: &str) {
        tracing::warn!(%delivery_id, attempts, reason, "giving up on webhook delivery");
        let result = sqlx::query(
            r#"
            UPDATE app_webhook_deliveries
            SET status = 'failed', attempts = $1, last_error = $2, updated_at = $3
            WHERE id = $4
            "#,
        )
        .bind(attempts)
        .bind(reason)
        .bind(Utc::now())
        .bind(delivery_id)
        .execute(&self.pool)
        .await;

        if let Err(error) = result {
            tracing::error!(%error, %delivery_id, "could not record webhook failure");
        }
    }

    async fn schedule_retry(&self, delivery_id: Uuid, attempts: i32, reason: &str) {
        if attempts >= MAX_ATTEMPTS {
            self.mark_failed(delivery_id, attempts, reason).await;
            return;
        }

        let next_attempt_at = next_attempt_after(attempts);
        tracing::warn!(%delivery_id, attempts, reason, %next_attempt_at, "webhook delivery failed, will retry");

        let result = sqlx::query(
            r#"
            UPDATE app_webhook_deliveries
            SET attempts = $1, last_error = $2, next_attempt_at = $3, updated_at = $4
            WHERE id = $5
            "#,
        )
        .bind(attempts)
        .bind(reason)
        .bind(next_attempt_at)
        .bind(Utc::now())
        .bind(delivery_id)
        .execute(&self.pool)
        .await;

        if let Err(error) = result {
            tracing::error!(%error, %delivery_id, "could not schedule webhook retry");
        }
    }
}

#[async_trait]
impl PurchaseCallback for AppWebhookDispatcher {
    async fn on_purchase_created(
        &self,
        _context: PurchaseCallbackContext,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        // Intentionally not delivered: the app just made this call and holds
        // the response, so an event telling it what it already knows is pure
        // noise. Only outcomes it can't otherwise observe are pushed.
        Ok(())
    }

    async fn on_purchase_status_changed(
        &self,
        _context: PurchaseStatusChangeContext,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        // Every transition worth reporting also fires one of the specific
        // callbacks below; sending both would double-deliver.
        Ok(())
    }

    async fn on_purchase_completed(
        &self,
        context: PurchaseCallbackContext,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.enqueue(
            context.purchase.app_id,
            "purchase.completed",
            purchase_payload(&context),
        )
        .await;
        Ok(())
    }

    async fn on_purchase_failed(
        &self,
        context: PurchaseCallbackContext,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.enqueue(
            context.purchase.app_id,
            "purchase.failed",
            purchase_payload(&context),
        )
        .await;
        Ok(())
    }

    async fn on_purchase_canceled(
        &self,
        context: PurchaseCallbackContext,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.enqueue(
            context.purchase.app_id,
            "purchase.canceled",
            purchase_payload(&context),
        )
        .await;
        Ok(())
    }
}

#[async_trait]
impl SubscriptionCallback for AppWebhookDispatcher {
    async fn on_subscription_status_changed(
        &self,
        context: SubscriptionCallbackContext,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.enqueue(
            context.subscription.app_id,
            "subscription.status_changed",
            json!({
                "subscription": context.subscription,
                "product": context.product,
                "user_id": context.user_id,
                "old_status": context.old_status,
                "new_status": context.new_status,
            }),
        )
        .await;
        Ok(())
    }
}

fn purchase_payload(context: &PurchaseCallbackContext) -> serde_json::Value {
    json!({
        "purchase": context.purchase,
        "product": context.product,
        "user_id": context.user_id,
    })
}

/// Exponential backoff from the attempt count just recorded.
fn next_attempt_after(attempts: i32) -> DateTime<Utc> {
    let multiplier = 1i64 << (attempts - 1).clamp(0, 10);
    Utc::now() + Duration::seconds(BASE_RETRY_DELAY_SECONDS * multiplier)
}

/// Signs `"{timestamp}.{body}"` rather than the body alone so a captured
/// request can't be replayed indefinitely -- receivers should reject a
/// timestamp far from their own clock.
fn sign(secret: &str, timestamp: i64, body: &str) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(format!("{timestamp}.{body}").as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
