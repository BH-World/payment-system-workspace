// These string unions mirror the Rust enums' default serde derive, which
// serializes unit variants as their PascalCase identifier (e.g.
// `PurchaseStatus::PastDue` -> "PastDue") — snake_case only applies to how
// sqlx stores them in Postgres, not to JSON.

export type PaymentProvider = 'Stripe' | 'Paypal';
export type ProductKind = 'OneTime' | 'Recurring';
export type BillingInterval = 'Month' | 'Year';
export type ProductStatus = 'Active' | 'Inactive' | 'OutOfStock' | 'Archived';
export type PurchaseStatus = 'Pending' | 'Completed' | 'Failed' | 'Canceled' | 'Refunded';
export type SubscriptionStatus = 'Pending' | 'Active' | 'PastDue' | 'Canceled' | 'Expired';

export interface Product {
  id: string;
  app_id: string;
  name: string;
  description: string | null;
  price: number;
  currency: string;
  stock_quantity: number | null;
  status: ProductStatus;
  image_url: string | null;
  metadata: unknown;
  kind: ProductKind;
  billing_interval: BillingInterval | null;
  billing_interval_count: number;
  stripe_enabled: boolean;
  paypal_enabled: boolean;
  paypal_plan_id: string | null;
  created_at: string;
  updated_at: string;
}

export interface CreateProductInput {
  // Which app owns the product. Admin-only: an app creating its own
  // product through /api/v1 gets this from its API key instead.
  app_id: string;
  name: string;
  description: string | null;
  price: number;
  currency: string;
  stock_quantity: number | null;
  image_url: string | null;
  kind: ProductKind;
  billing_interval: BillingInterval | null;
  billing_interval_count: number | null;
  stripe_enabled: boolean;
  paypal_enabled: boolean;
  paypal_plan_id: string | null;
}

export interface ProductPurchase {
  id: string;
  app_id: string;
  product_id: string;
  user_id: string;
  payment_provider: PaymentProvider;
  provider_checkout_id: string | null;
  provider_payment_id: string | null;
  quantity: number;
  unit_price: number;
  total_amount: number;
  currency: string;
  status: PurchaseStatus;
  created_at: string;
  updated_at: string;
}

export interface ProductSubscription {
  id: string;
  app_id: string;
  product_id: string;
  user_id: string;
  payment_provider: PaymentProvider;
  provider_subscription_id: string | null;
  provider_customer_id: string | null;
  status: SubscriptionStatus;
  current_period_start: string | null;
  current_period_end: string | null;
  cancel_at_period_end: boolean;
  created_at: string;
  updated_at: string;
}

// The app registry: one row per external client integrating with this
// payment system. Created only from the admin console -- there is no
// self-signup.

export type AppStatus = 'Active' | 'Disabled';

// The id the built-in storefront and all pre-multi-tenancy rows belong to.
export const BUILT_IN_STOREFRONT_APP_ID = '00000000-0000-0000-0000-000000000000';

export interface App {
  id: string;
  name: string;
  api_key_prefix: string;
  webhook_url: string | null;
  status: AppStatus;
  created_at: string;
  updated_at: string;
}

// Only ever returned by app creation and key rotation. The plaintext key is
// not stored server-side and cannot be retrieved again.
export interface AppWithSecrets extends App {
  api_key: string;
  webhook_secret: string;
}

export type WebhookDeliveryStatus = 'pending' | 'delivered' | 'failed';

export interface WebhookDelivery {
  id: string;
  app_id: string;
  event_type: string;
  status: WebhookDeliveryStatus;
  attempts: number;
  last_error: string | null;
  next_attempt_at: string;
  delivered_at: string | null;
  created_at: string;
}
