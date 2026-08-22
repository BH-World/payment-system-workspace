import { useEffect, useState } from 'react';
import { api, ApiError } from '../api';
import { useAuth } from '../auth';
import { useApps } from '../useApps';
import type { PaymentProvider, ProductSubscription, SubscriptionStatus } from '../types';

const STATUSES: SubscriptionStatus[] = ['Pending', 'Active', 'PastDue', 'Canceled', 'Expired'];
const PROVIDERS: PaymentProvider[] = ['Stripe', 'Paypal'];

export default function Subscriptions() {
  const { logout } = useAuth();
  const { apps, appName } = useApps();
  const [subscriptions, setSubscriptions] = useState<ProductSubscription[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState<SubscriptionStatus | ''>('');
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
      const data = await api.get<{ subscriptions: ProductSubscription[] }>(
        `/admin/subscriptions${query ? `?${query}` : ''}`,
      );
      setSubscriptions(data.subscriptions);
    } catch (err) {
      if (err instanceof ApiError && err.status === 401) {
        logout();
        return;
      }
      setError(err instanceof Error ? err.message : 'Failed to load subscriptions');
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
        <h1>Subscriptions</h1>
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
          <select value={status} onChange={(e) => setStatus(e.target.value as SubscriptionStatus | '')}>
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
              <th>Subscription</th>
              <th>App</th>
              <th>User</th>
              <th>Product</th>
              <th>Provider</th>
              <th>Provider sub id</th>
              <th>Status</th>
              <th>Current period end</th>
              <th>Cancel at period end</th>
            </tr>
          </thead>
          <tbody>
            {subscriptions.map((subscription) => (
              <tr key={subscription.id}>
                <td className="mono">{subscription.id}</td>
                <td>{appName(subscription.app_id)}</td>
                <td className="mono">{subscription.user_id}</td>
                <td className="mono">{subscription.product_id}</td>
                <td>{subscription.payment_provider}</td>
                <td className="mono">{subscription.provider_subscription_id ?? '—'}</td>
                <td>
                  <span className={`badge badge-${subscription.status.toLowerCase()}`}>
                    {subscription.status}
                  </span>
                </td>
                <td>
                  {subscription.current_period_end
                    ? new Date(subscription.current_period_end).toLocaleString()
                    : '—'}
                </td>
                <td>{subscription.cancel_at_period_end ? 'Yes' : 'No'}</td>
              </tr>
            ))}
            {subscriptions.length === 0 && (
              <tr>
                <td colSpan={9}>No subscriptions yet.</td>
              </tr>
            )}
          </tbody>
        </table>
      )}
    </div>
  );
}
