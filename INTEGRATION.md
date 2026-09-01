# Integrating an external app

This payment system can be driven by an app that isn't part of this
repository. Your app keeps its own users and its own product decisions; this
service owns the Stripe and PayPal integrations, the checkout state machine,
stock, and the purchase/subscription records.

Payments settle to **this deployment's** Stripe and PayPal accounts, not
yours. You are a tenant of the catalog and the reporting, not of the merchant
account — settlement between us is out of band.

## 1. Get credentials

Apps are created from the admin console (**Apps → New app**); there is no
self-signup. You receive two secrets, shown exactly once:

| Secret | Looks like | Used for |
| --- | --- | --- |
| API key | `psk_…` | Authenticating your requests |
| Webhook signing secret | `whsec_…` | Verifying events we send you |

The API key is stored only as a SHA-256 hash and cannot be recovered — if it
is lost or leaked, rotate it from the console. Rotation invalidates the old
key immediately and leaves the signing secret untouched.

## 2. Call the API

Base URL: `https://<host>/api/v1`. Send your key on every request:

```
X-API-Key: psk_…
```

`Authorization: Bearer psk_…` works identically, if that suits your HTTP
client better.

Every endpoint is scoped to your app. Another app's products, purchases and
subscriptions are reported as `404 Not Found`, never as `403` — you cannot
tell whether an id you don't own exists.

### Catalog

```
GET    /api/v1/products              # your catalog
GET    /api/v1/products/{id}
POST   /api/v1/products              # create
PUT    /api/v1/products/{id}         # update
DELETE /api/v1/products/{id}         # archive (soft delete)
```

Creating a product:

```jsonc
POST /api/v1/products
{
  "name": "Pro plan",
  "description": "Everything, monthly",
  "price": 2500,              // minor units — 2500 = 25.00
  "currency": "eur",
  "stock_quantity": null,     // null = unlimited
  "image_url": null,
  "metadata": null,           // free-form JSON, echoed back untouched
  "kind": "Recurring",        // "OneTime" (default) or "Recurring"
  "billing_interval": "Month",
  "billing_interval_count": 1,
  "stripe_enabled": true,
  "paypal_enabled": false,
  "paypal_plan_id": null      // optional even for Recurring + PayPal — see below
}
```

PayPal has no dynamic subscription pricing, so a `Recurring` product that
enables PayPal needs a billing plan behind it. You do **not** have to create
that plan yourself: leave `paypal_plan_id` as `null` and we build the PayPal
Catalog Product + Billing Plan from the product's own `name`, `description`,
`price`, `currency` and billing interval. This happens on both `POST` and
`PUT`, so enabling PayPal on a product that already exists works too. The
generated id is stored on the product and comes back on subsequent `GET`s.

Pass a `paypal_plan_id` only to reuse a plan you already built in PayPal
yourself — an explicit id is always trusted over auto-creating a new plan.

One exception: an app owned by a self-service seller cannot enable PayPal on
a `Recurring` product at all, auto-created plan or not — see
[Self-service sellers](#self-service-sellers).

`billing_interval: "Year"` maps to a yearly PayPal plan; anything else maps
to monthly.

> **PayPal plan pricing is immutable once created.** Changing `price`,
> `currency` or the billing interval on a product that is already linked to
> a PayPal plan does not rewrite that plan — the old plan keeps its original
> pricing. Create a new product if you need to reprice a live PayPal
> subscription.

`stripe_enabled` and `paypal_enabled` gate checkout per provider, and both
are omittable — but they do **not** default the same way. `stripe_enabled`
defaults to `true`, `paypal_enabled` to `false`, so a product created without
mentioning the flags accepts Stripe and rejects PayPal. Starting a purchase or
a subscription with a provider the product does not have enabled fails up
front with:

```
400 {"error":"Provider not enabled for this product"}
```

Send both flags explicitly rather than relying on the defaults.

### One-time purchases

```jsonc
POST /api/v1/products/purchase
{
  "product_id": "…",
  "user_id": "…",             // a UUID *you* choose, stable per end user
  "quantity": 1,
  "provider": "Stripe",       // or "Paypal"
  "success_url": "https://yourapp.example/thanks",
  "cancel_url": "https://yourapp.example/cart"
}
```

Returns `{ purchase_id, provider, checkout_url, total_amount, currency }`.
Redirect the buyer to `checkout_url`.

`user_id` is opaque to us and only has to be unique **within your app** — two
apps may reuse the same value without colliding.

**Stripe** captures on approval; the purchase becomes `Completed` when
Stripe's webhook reaches us. **PayPal** does not — after the buyer is
redirected back, take the `token` query parameter and call:

```
POST /api/v1/products/purchases/paypal/{order_id}/capture
```

This is idempotent, so a page refresh or duplicate redirect is safe.

### Subscriptions

```jsonc
POST /api/v1/products/subscribe
{
  "product_id": "…",
  "user_id": "…",
  "provider": "Stripe",
  "success_url": "https://yourapp.example/thanks",
  "cancel_url": "https://yourapp.example/plans",
  "customer_email": "buyer@example.com"   // Stripe only; optional
}
```

Returns `{ subscription_id, provider, checkout_url }`.

A PayPal subscription needs the product's billing plan to already exist.
Normally it does — it is created the moment PayPal is enabled on the product
(see above). A product predating that behaviour can still carry
`paypal_enabled: true` with no plan, and reports:

```
400 {"error":"PayPal plan id is required for this recurring product"}
```

A single `PUT` on that product fixes it by creating the missing plan.

### Cancelling a subscription

```jsonc
POST /api/v1/products/subscriptions/{id}/cancel
{
  "at_period_end": true    // optional; the whole body is optional too
}
```

Returns the updated subscription. Idempotent — cancelling an already
`Canceled` or `Expired` subscription is a no-op that returns the current
state.

The two providers genuinely differ here, and your users will notice:

- **Stripe** honours `at_period_end`. With `true` (the default) the
  subscription keeps running to the end of the period the user already paid
  for; the response still reads `"status": "Active"`, now with
  `"cancel_at_period_end": true`, and the status only becomes `Canceled`
  later — you learn about it through `subscription.status_changed`. With
  `false` it ends immediately and the response already says `Canceled`.
- **PayPal** has no equivalent toggle; its API always cancels immediately.
  `at_period_end` is accepted but cannot be honoured, and the status always
  comes back `Canceled`. **Letting the user keep what they already paid for
  is your job, not ours** — do not revoke entitlement on the event alone if
  you sold them a period.

A subscription whose checkout was never completed has no provider-side id
yet and cannot be cancelled upstream:

```
409 {"error":"Subscription has not been confirmed by the provider yet"}
```

There is no resume endpoint. Stripe can reverse a pending
`cancel_at_period_end`, PayPal cannot, so the capability would exist for
only one provider; re-subscribing works for both.

> `cancel_at_period_end` is only written by this endpoint. A cancellation
> the user performs in Stripe's own billing portal still arrives as a
> `subscription.status_changed` event, but the flag on our record is not
> updated ahead of it.

### Reading state

```
GET /api/v1/products/purchases/{id}
GET /api/v1/products/purchases/user/{user_id}
GET /api/v1/products/subscriptions/{id}
GET /api/v1/products/subscriptions/user/{user_id}
```

`PurchaseStatus` is one of `Pending`, `Completed`, `Failed`, `Canceled`,
`Refunded`. `SubscriptionStatus` is one of `Pending`, `Active`, `PastDue`,
`Canceled`, `Expired`.

## 3. Receive events

Register a webhook URL when your app is created (or later, from the console).
Leave it blank to poll the endpoints above instead.

We POST JSON:

```jsonc
{
  "id": "b1f0…",                       // delivery id — use this to dedupe
  "type": "purchase.completed",
  "created_at": "2026-08-22T10:09:00Z",
  "data": {
    "purchase": { /* full purchase, including app_id and user_id */ },
    "product":  { /* full product */ },
    "user_id":  "…"
  }
}
```

Event types:

| Type | Fires when |
| --- | --- |
| `purchase.completed` | Payment captured |
| `purchase.failed` | Provider reported failure; stock is restored |
| `purchase.canceled` | Purchase canceled; stock is restored |
| `subscription.status_changed` | Any subscription status transition — carries `old_status` and `new_status` |

There is deliberately no event for purchase *creation*: you made that call
and already hold the response.

### Verifying the signature

Each request carries:

```
X-Payment-Signature: t=1787479703,v1=<hex hmac>
X-Payment-Delivery-Id: <same as body id>
```

`v1` is `HMAC-SHA256(signing_secret, "{t}.{raw request body}")`, hex-encoded.
Verify against the **raw** body, before any JSON parsing or re-serialization.

```python
import hmac, hashlib

def verify(raw_body: bytes, header: str, secret: str) -> bool:
    parts = dict(p.split("=", 1) for p in header.split(","))
    expected = hmac.new(
        secret.encode(), f"{parts['t']}.".encode() + raw_body, hashlib.sha256
    ).hexdigest()
    return hmac.compare_digest(expected, parts["v1"])
```

Reject a timestamp far from your own clock — signing includes `t` precisely
so a captured request can't be replayed forever.

### Delivery semantics

Delivery is **at least once**: events are queued before any HTTP is
attempted, so a receiver that is down gets a retry rather than a lost
payment. Be idempotent on the event `id`.

- Respond `2xx` to acknowledge. Anything else is a failure.
- Retries use exponential backoff — 30s, 1m, 2m, 4m, 8m, 16m — then the
  delivery is marked `failed` and abandoned.
- A `4xx` other than `408`/`429` is treated as a permanent refusal and is not
  retried; retrying an unchanged body wouldn't help.
- Respond quickly: requests time out after 10 seconds. Acknowledge first, do
  your work afterwards.

Treat webhooks as a notification and the `GET` endpoints as the source of
truth. An operator can see every delivery attempt, with its error, under
**Apps → Recent webhook deliveries** in the console.

## Operator notes

New environment variables, all optional:

| Variable | Default | Purpose |
| --- | --- | --- |
| `STOREFRONT_APP_ID` | all-zero UUID | Which app the bundled `/store` page sells for |
| `CORS_ALLOWED_ORIGINS` | unset (CORS off) | Comma-separated origins allowed to call the API from a browser |
| `RUST_LOG` | `info` | Log filter |

The bundled storefront at `/store` is a browser page and cannot hold a secret,
so it does not present an API key. It is scoped server-side to
`STOREFRONT_APP_ID` and reaches the API on the unversioned `/api/products…`
paths, which expose no catalog-write routes. A real browser-based
integration should do the same: call this API from your own backend, and
never ship an API key to a browser.

## Self-service sellers

Since this feature shipped, `apps` has a second population alongside
integrator apps: every seller who signs up (`POST /api/seller/signup`) gets
their own linked `apps` row (`kind = 'seller'`) purely so their catalog
reuses the same isolation integrator apps get. **The "no self-signup"
statement above applies only to `kind = 'integrator'` apps** — the admin
console's app list defaults to showing only that population
(`GET /api/admin/apps?kind=integrator`; pass `kind=seller` or `kind=all` to
see the rest). A seller-kind app is never issued an API key, so it has no
`/api/v1/*` access and nothing here for it to leak.

Sellers authenticate with their own session token (`POST /api/seller/login`,
`Authorization: Bearer <token>`, ~4h TTL) against `/api/seller/products`,
`/api/seller/products/purchase`, etc. — the same handlers integrator apps
use under `/api/v1`, just scoped by session instead of API key. A seller
connects their own Stripe/PayPal account from `/api/seller/connect/...`
(Stripe: classic OAuth; PayPal: Partner Referrals) so their sales settle
directly to them instead of this deployment's own accounts — see the
`Seller: bring-your-own-merchant-account` design notes in the repo's plan
history for the full mechanism (destination charges / `payee.merchant_id`,
no OAuth secrets ever stored, only the public connected-account id).

Each seller also gets a public storefront at `/store/{slug}` (their own
catalog only, read/purchase/subscribe — never catalog-write routes).

New environment variables this feature requires (all required, following
this repo's fail-fast-at-startup convention — see `src/main.rs`):

| Variable | Purpose |
| --- | --- |
| `SELLER_TOKEN_SECRET` | HMAC key for seller session tokens (distinct from `ADMIN_TOKEN_SECRET`) |
| `STRIPE_CONNECT_CLIENT_ID` | Platform's Stripe Connect OAuth client id (`ca_...`) — from Stripe Dashboard → Connect → OAuth settings, which must have OAuth explicitly enabled |
| `STRIPE_CONNECT_REDIRECT_URI` | Must exactly match a redirect URI registered against the client id above |
| `STRIPE_CONNECT_WEBHOOK_SECRET` | Signing secret for a *second* Stripe webhook endpoint (`/api/seller/connect/stripe/webhook`) subscribed to `account.application.deauthorized` — separate from `STRIPE_WEBHOOK_SECRET`, since each registered endpoint gets its own |
| `PAYPAL_PARTNER_ID` | This platform's PayPal partner merchant id — requires PayPal partner approval first |
| `PAYPAL_BN_CODE` | Partner attribution (BN) code PayPal issues on partner approval |
| `PAYPAL_PARTNER_REFERRAL_RETURN_URL` | Where PayPal redirects a seller after onboarding (`/api/seller/connect/paypal/return`) |
| `PAYPAL_PARTNER_WEBHOOK_ID` | A *second* PayPal webhook (`/api/seller/connect/paypal/webhook`) subscribed to `MERCHANT.ONBOARDING.COMPLETED` — separate from `PAYPAL_WEBHOOK_ID` |
| `SELLER_FRONTEND_BASE_URL` (optional, defaults to same-origin relative paths) | Where to redirect a seller's browser back to after a connect flow, if the frontend is ever hosted elsewhere |

**PayPal recurring subscriptions cannot route to a connected seller** —
PayPal's Billing Plans/Subscriptions API has no equivalent of Orders v2's
`payee.merchant_id`. A seller-owned app is rejected outright if it tries to
enable PayPal on a `Recurring` product. Stripe subscriptions to a connected
seller are fully supported.
