-- Registry of the external apps allowed to use this payment system, plus the
-- outbound webhook queue used to notify them. Owned by the composition root
-- rather than the product crate: that crate scopes its rows by an opaque
-- `app_id` and deliberately knows nothing about API keys or webhooks.
--
-- Re-run on every boot, so every statement must be idempotent.

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'app_status') THEN
        CREATE TYPE app_status AS ENUM (
            'active',
            'disabled'
        );
    END IF;
END $$;

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'webhook_delivery_status') THEN
        CREATE TYPE webhook_delivery_status AS ENUM (
            'pending',
            'delivered',
            'failed'
        );
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS apps (
    id UUID PRIMARY KEY,
    name VARCHAR(255) NOT NULL,
    -- SHA-256 hex of the API key. The plaintext is shown once at creation
    -- and never stored.
    api_key_hash TEXT NOT NULL,
    api_key_prefix TEXT NOT NULL,
    webhook_url TEXT,
    -- Stored in the clear because it is a symmetric HMAC key: we have to
    -- reproduce the signature the receiving app verifies.
    webhook_secret TEXT NOT NULL,
    status app_status NOT NULL DEFAULT 'active',
    created_at TIMESTAMP WITH TIME ZONE NOT NULL,
    updated_at TIMESTAMP WITH TIME ZONE NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_apps_api_key_hash ON apps(api_key_hash);

-- One row per event we owe an app. Persisted before any HTTP is attempted so
-- a crash mid-delivery retries rather than silently dropping the event.
CREATE TABLE IF NOT EXISTS app_webhook_deliveries (
    id UUID PRIMARY KEY,
    app_id UUID NOT NULL REFERENCES apps(id),
    event_type TEXT NOT NULL,
    payload JSONB NOT NULL,
    status webhook_delivery_status NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    next_attempt_at TIMESTAMP WITH TIME ZONE NOT NULL,
    delivered_at TIMESTAMP WITH TIME ZONE,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL,
    updated_at TIMESTAMP WITH TIME ZONE NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_app_webhook_deliveries_app_id ON app_webhook_deliveries(app_id);
CREATE INDEX IF NOT EXISTS idx_app_webhook_deliveries_created_at ON app_webhook_deliveries(created_at DESC);
-- Drives the retry worker's claim query.
CREATE INDEX IF NOT EXISTS idx_app_webhook_deliveries_pending
    ON app_webhook_deliveries(next_attempt_at)
    WHERE status = 'pending';
