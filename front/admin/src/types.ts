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
