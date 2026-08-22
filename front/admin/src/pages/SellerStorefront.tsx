import { useEffect, useMemo, useState } from 'react';
import { Link, useParams, useSearchParams } from 'react-router-dom';
import { api, ApiError } from '../api';
import type { PaymentProvider, Product } from '../types';

const CUSTOMER_ID_KEY = 'store_customer_id';

function getCustomerId(): string {
  let id = localStorage.getItem(CUSTOMER_ID_KEY);
  if (!id) {
    id = crypto.randomUUID();
    localStorage.setItem(CUSTOMER_ID_KEY, id);
  }
  return id;
}

function availableProviders(product: Product): PaymentProvider[] {
  const providers: PaymentProvider[] = [];
  if (product.stripe_enabled) providers.push('Stripe');
  if (product.paypal_enabled) providers.push('Paypal');
  return providers;
}

interface BuyState {
  provider: PaymentProvider;
  quantity: string;
  email: string;
}

/// A seller's own public storefront at `/store/:sellerSlug`. Same purchase
/// flow as the bundled `/store` page (Store.tsx), just talking to
/// `/api/store/{slug}/products...` (dynamically scoped by the backend's
/// `seller_storefront` middleware) instead of the fixed-app
/// `/api/products...` mount.
export default function SellerStorefront() {
  const { sellerSlug } = useParams<{ sellerSlug: string }>();
  const [products, setProducts] = useState<Product[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [buying, setBuying] = useState<string | null>(null);
  const [buyState, setBuyState] = useState<Record<string, BuyState>>({});
  const [searchParams] = useSearchParams();
  const [paypalCapture, setPaypalCapture] = useState<'pending' | 'completed' | 'failed' | null>(null);

  const basePath = `/store/${sellerSlug}`;
  const status = searchParams.get('status');
  const paypalOrderToken = searchParams.get('token');

  useEffect(() => {
    if (status !== 'success' || !paypalOrderToken || !sellerSlug) return;
    let cancelled = false;
    setPaypalCapture('pending');
    api
      .post<{ status: string }>(`${basePath}/products/purchases/paypal/${paypalOrderToken}/capture`)
      .then((purchase) => {
        if (!cancelled) setPaypalCapture(purchase.status === 'Completed' ? 'completed' : 'failed');
      })
      .catch(() => {
        if (!cancelled) setPaypalCapture('failed');
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status, paypalOrderToken, sellerSlug]);

  useEffect(() => {
    if (!sellerSlug) return;
    const load = async () => {
      setLoading(true);
      setError(null);
      try {
        const data = await api.get<{ products: Product[] }>(`${basePath}/products?status=Active`);
        setProducts(data.products);
        setBuyState((prev) => {
          const next = { ...prev };
          for (const product of data.products) {
            if (!next[product.id]) {
              const providers = availableProviders(product);
              next[product.id] = { provider: providers[0] ?? 'Stripe', quantity: '1', email: '' };
            }
          }
          return next;
        });
      } catch (err) {
        setError(
          err instanceof ApiError && err.status === 404
            ? 'This storefront does not exist.'
            : err instanceof Error
              ? err.message
              : 'Failed to load products',
        );
      } finally {
        setLoading(false);
      }
    };
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sellerSlug]);

  const updateBuyState = (id: string, patch: Partial<BuyState>) => {
    setBuyState((prev) => ({ ...prev, [id]: { ...prev[id], ...patch } }));
  };

  const buy = async (product: Product) => {
    const state = buyState[product.id];
    setBuying(product.id);
    setError(null);
    try {
      const successUrl = `${window.location.origin}${basePath}?status=success`;
      const cancelUrl = `${window.location.origin}${basePath}?status=cancel`;
      if (product.kind === 'Recurring') {
        const response = await api.post<{ checkout_url: string }>(`${basePath}/products/subscribe`, {
          product_id: product.id,
          user_id: getCustomerId(),
          provider: state.provider,
          success_url: successUrl,
          cancel_url: cancelUrl,
          customer_email: state.email || null,
        });
        window.location.href = response.checkout_url;
      } else {
        const response = await api.post<{ checkout_url: string }>(`${basePath}/products/purchase`, {
          product_id: product.id,
          user_id: getCustomerId(),
          quantity: Number(state.quantity) || 1,
          provider: state.provider,
          success_url: successUrl,
          cancel_url: cancelUrl,
        });
        window.location.href = response.checkout_url;
      }
    } catch (err) {
      setError(err instanceof ApiError ? err.message : 'Failed to start checkout');
      setBuying(null);
    }
  };

  const banner = useMemo(() => {
    if (status === 'success' && paypalOrderToken) {
      if (paypalCapture === 'completed') return { kind: 'success', text: 'Payment completed — thank you!' };
      if (paypalCapture === 'failed') return { kind: 'cancel', text: 'PayPal payment could not be completed.' };
      return { kind: 'success', text: 'Finalizing your PayPal payment…' };
    }
    if (status === 'success') return { kind: 'success', text: 'Checkout started — complete payment to finish your order.' };
    if (status === 'cancel') return { kind: 'cancel', text: 'Checkout was canceled.' };
    return null;
  }, [status, paypalOrderToken, paypalCapture]);

  return (
    <div className="store-page">
      <nav className="nav">
        <span className="brand">{sellerSlug}</span>
        <Link to="/store" className="store-admin-link">
          hb-world store
        </Link>
      </nav>
      <main className="content">
        <div className="page-header">
          <h1>Products</h1>
        </div>

        {banner && <p className={banner.kind === 'success' ? 'hint' : 'error-text'}>{banner.text}</p>}
        {error && <p className="error-text">{error}</p>}

        {loading ? (
          <p>Loading…</p>
        ) : (
          <div className="store-grid">
            {products.map((product) => {
              const providers = availableProviders(product);
              const state = buyState[product.id];
              const canBuy = providers.length > 0 && state !== undefined;
              return (
                <div className="card store-card" key={product.id}>
                  {product.image_url && <img className="store-card-image" src={product.image_url} alt={product.name} />}
                  <h2>{product.name}</h2>
                  {product.description && <p className="store-card-desc">{product.description}</p>}
                  <p className="store-card-price">
                    {(product.price / 100).toFixed(2)} {product.currency.toUpperCase()}
                    {product.kind === 'Recurring' && (
                      <span className="text-muted"> / {product.billing_interval_count > 1 ? `${product.billing_interval_count} ` : ''}{(product.billing_interval ?? 'Month').toLowerCase()}</span>
                    )}
                  </p>

                  {!canBuy && <p className="hint">Not available for purchase right now.</p>}

                  {canBuy && (
                    <div className="store-card-form">
                      {providers.length > 1 && (
                        <label>
                          Provider
                          <select
                            value={state.provider}
                            onChange={(e) => updateBuyState(product.id, { provider: e.target.value as PaymentProvider })}
                          >
                            {providers.map((p) => (
                              <option key={p} value={p}>
                                {p}
                              </option>
                            ))}
                          </select>
                        </label>
                      )}

                      {product.kind === 'OneTime' && (
                        <label>
                          Quantity
                          <input
                            type="number"
                            min={1}
                            max={product.stock_quantity ?? undefined}
                            value={state.quantity}
                            onChange={(e) => updateBuyState(product.id, { quantity: e.target.value })}
                          />
                        </label>
                      )}

                      {product.kind === 'Recurring' && state.provider === 'Stripe' && (
                        <label>
                          Email (optional)
                          <input
                            type="email"
                            value={state.email}
                            onChange={(e) => updateBuyState(product.id, { email: e.target.value })}
                          />
                        </label>
                      )}

                      <button disabled={buying === product.id} onClick={() => buy(product)}>
                        {buying === product.id
                          ? 'Redirecting…'
                          : product.kind === 'Recurring'
                            ? 'Subscribe'
                            : 'Buy'}
                      </button>
                    </div>
                  )}
                </div>
              );
            })}
            {products.length === 0 && <p>No products available.</p>}
          </div>
        )}
      </main>
    </div>
  );
}
