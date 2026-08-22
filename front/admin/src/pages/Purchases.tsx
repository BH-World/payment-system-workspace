import { useEffect, useState } from 'react';
import { api, ApiError } from '../api';
import { useAuth } from '../auth';
import { useApps } from '../useApps';
import type { PaymentProvider, ProductPurchase, PurchaseStatus } from '../types';

const STATUSES: PurchaseStatus[] = ['Pending', 'Completed', 'Failed', 'Canceled', 'Refunded'];
const PROVIDERS: PaymentProvider[] = ['Stripe', 'Paypal'];

export default function Purchases() {
  const { logout } = useAuth();
  const { apps, appName } = useApps();
  const [purchases, setPurchases] = useState<ProductPurchase[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState<PurchaseStatus | ''>('');
  const [provider, setProvider] = useState<PaymentProvider | ''>('');
  const [appId, setAppId] = useState('');

  const load = async () => {
    setLoading(true);
    setError(null);
    try {
      const params = new URLSearchParams();
      if (status) params.set('status', status);
      if (provider) params.set('provider', provider);
      if (appId) params.set('app_id', appId);
      const query = params.toString();
      const data = await api.get<{ purchases: ProductPurchase[] }>(
        `/admin/purchases${query ? `?${query}` : ''}`,
      );
      setPurchases(data.purchases);
    } catch (err) {
      if (err instanceof ApiError && err.status === 401) {
        logout();
        return;
      }
      setError(err instanceof Error ? err.message : 'Failed to load purchases');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status, provider, appId]);

  return (
    <div>
      <div className="page-header">
        <h1>Purchases</h1>
      </div>

      <div className="filters">
        <label>
          App
          <select value={appId} onChange={(e) => setAppId(e.target.value)}>
            <option value="">All</option>
            {apps.map((app) => (
              <option key={app.id} value={app.id}>
                {app.name}
              </option>
            ))}
          </select>
        </label>
        <label>
          Status
          <select value={status} onChange={(e) => setStatus(e.target.value as PurchaseStatus | '')}>
            <option value="">All</option>
            {STATUSES.map((s) => (
              <option key={s} value={s}>
                {s}
              </option>
            ))}
          </select>
        </label>
        <label>
          Provider
          <select value={provider} onChange={(e) => setProvider(e.target.value as PaymentProvider | '')}>
            <option value="">All</option>
            {PROVIDERS.map((p) => (
              <option key={p} value={p}>
                {p}
              </option>
            ))}
          </select>
        </label>
      </div>

      {error && <p className="error-text">{error}</p>}

      {loading ? (
        <p>Loading…</p>
      ) : (
        <table className="table">
          <thead>
            <tr>
              <th>Purchase</th>
              <th>App</th>
              <th>User</th>
              <th>Product</th>
              <th>Qty</th>
              <th>Total</th>
              <th>Provider</th>
              <th>Status</th>
              <th>Created</th>
            </tr>
          </thead>
          <tbody>
            {purchases.map((purchase) => (
              <tr key={purchase.id}>
                <td className="mono">{purchase.id}</td>
                <td>{appName(purchase.app_id)}</td>
                <td className="mono">{purchase.user_id}</td>
                <td className="mono">{purchase.product_id}</td>
                <td>{purchase.quantity}</td>
                <td>
                  {(purchase.total_amount / 100).toFixed(2)} {purchase.currency.toUpperCase()}
                </td>
                <td>{purchase.payment_provider}</td>
                <td>
                  <span className={`badge badge-${purchase.status.toLowerCase()}`}>{purchase.status}</span>
                </td>
                <td>{new Date(purchase.created_at).toLocaleString()}</td>
              </tr>
            ))}
            {purchases.length === 0 && (
              <tr>
                <td colSpan={9}>No purchases yet.</td>
              </tr>
            )}
          </tbody>
        </table>
      )}
    </div>
  );
}
