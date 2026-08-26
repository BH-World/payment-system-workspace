-- Self-service seller accounts: real end users who sign up, connect their own
-- Stripe/PayPal account, and sell through their own product catalog. Owned by
-- the composition root, same as `apps` -- the product crate stays ignorant of
-- this entirely and only ever sees an opaque `app_id`.
--
-- A seller is modeled as a human-authenticated variant of an `app`: signup
-- provisions a linked `apps` row (see the `owner_seller_id`/`kind` columns
-- added below) so the seller's catalog reuses the product crate's existing
-- `AppScope` machinery for free. Deliberately NOT named "users" -- the
-- product crate already has an unrelated `user_id` column on purchases (an
-- opaque, per-app buyer id chosen by integrating apps, not a real account)
-- and reusing that name here would collide with it.
--
-- Re-run on every boot, so every statement must be idempotent. Must run
-- after apps.sql, since the `apps` ALTERs below reference `sellers(id)`.

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'seller_status') THEN
        CREATE TYPE seller_status AS ENUM (
            'active',
            'disabled'
        );
    END IF;
END $$;

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'seller_payment_provider') THEN
        CREATE TYPE seller_payment_provider AS ENUM (
            'stripe',
            'paypal'
        );
    END IF;
END $$;

-- 'pending' = onboarding started but not confirmed able to receive funds yet
-- (see seller_payment_accounts.rs -- a completed OAuth/onboarding redirect
-- alone does not imply this; PayPal in particular requires checking
-- `payments_receivable` before trusting a connected account with real
-- checkouts). 'restricted' = was onboarded, then Stripe's
-- `account.application.deauthorized` webhook (or PayPal's consent-revoked
-- equivalent) told us the seller disconnected us.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'seller_payment_account_status') THEN
        CREATE TYPE seller_payment_account_status AS ENUM (
            'pending',
            'onboarded',
            'restricted'
        );
    END IF;
END $$;

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'app_kind') THEN
        CREATE TYPE app_kind AS ENUM (
            'integrator',
            'seller'
        );
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS sellers (
    id UUID PRIMARY KEY,
    email TEXT NOT NULL,
    -- Argon2id PHC string (includes its own salt) -- see seller_auth.rs.
    password_hash TEXT NOT NULL,
    display_name VARCHAR(255) NOT NULL,
    status seller_status NOT NULL DEFAULT 'active',
    created_at TIMESTAMP WITH TIME ZONE NOT NULL,
    updated_at TIMESTAMP WITH TIME ZONE NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_sellers_email ON sellers(LOWER(email));

-- One row per (seller, provider) they've connected. Deliberately holds only
-- the public account identifier (Stripe's `acct_...`, PayPal's merchant id)
-- -- never an OAuth access/refresh token. Destination charges (Stripe) and
-- `payee.merchant_id` (PayPal) let the platform route funds using only that
-- public id plus the platform's own credentials, so there is no seller
-- secret to protect here at all.
CREATE TABLE IF NOT EXISTS seller_payment_accounts (
    id UUID PRIMARY KEY,
    seller_id UUID NOT NULL REFERENCES sellers(id),
    provider seller_payment_provider NOT NULL,
    external_account_id TEXT NOT NULL,
    status seller_payment_account_status NOT NULL DEFAULT 'pending',
    created_at TIMESTAMP WITH TIME ZONE NOT NULL,
    updated_at TIMESTAMP WITH TIME ZONE NOT NULL,
    UNIQUE (seller_id, provider)
);

CREATE INDEX IF NOT EXISTS idx_seller_payment_accounts_seller_id ON seller_payment_accounts(seller_id);

-- Extend the pre-existing `apps` registry (apps.sql) rather than modeling
-- sellers' catalogs separately: every product-crate query is already keyed
-- purely off `app_id`, so a seller's own `apps` row gives their catalog the
-- exact same isolation an integrator app gets, for free.
--
-- `kind` distinguishes the two populations that now share this table --
-- apps.rs's and admin_apps.rs's "no self-signup" doc comments are only true
-- of `kind = 'integrator'` rows; `kind = 'seller'` rows are provisioned by
-- sellers.rs on signup and must never be issued a real API key (unlike
-- AppService::create, which always issues one -- see sellers.rs).
ALTER TABLE apps ADD COLUMN IF NOT EXISTS owner_seller_id UUID REFERENCES sellers(id);
ALTER TABLE apps ADD COLUMN IF NOT EXISTS kind app_kind NOT NULL DEFAULT 'integrator';
-- Public URL segment for a seller's storefront (e.g. /store/{slug}). NULL
-- for integrator apps, which have no public storefront of their own.
ALTER TABLE apps ADD COLUMN IF NOT EXISTS slug TEXT;

CREATE UNIQUE INDEX IF NOT EXISTS idx_apps_slug ON apps(slug) WHERE slug IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_apps_owner_seller_id ON apps(owner_seller_id) WHERE owner_seller_id IS NOT NULL;
