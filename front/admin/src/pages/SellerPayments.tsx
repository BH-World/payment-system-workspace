import { useEffect, useState } from 'react';
import { useSearchParams } from 'react-router-dom';
import { sellerApi, SellerApiError } from '../sellerApi';
import { useSellerAuth } from '../sellerAuth';

type AccountStatus = 'Pending' | 'Onboarded' | 'Restricted';
type Provider = 'Stripe' | 'Paypal';

export default function SellerPayments() {
  const { logout } = useSellerAuth();
  const [accounts, setAccounts] = useState<Record<Provider, AccountStatus | null>>({
    Stripe: null,
    Paypal: null,
  });
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [connecting, setConnecting] = useState<Provider | null>(null);
  const [searchParams] = useSearchParams();

  const redirectProvider = searchParams.get('provider');
  const redirectStatus = searchParams.get('status');

  const load = async () => {
    setLoading(true);
    setError(null);
    try {
      // Backend returns [provider, status] tuples.
      const data = await sellerApi.get<{ accounts: [Provider, AccountStatus][] }>(
        '/seller/connect/status',
      );
      const next: Record<Provider, AccountStatus | null> = { Stripe: null, Paypal: null };
      for (const [provider, status] of data.accounts) {
        next[provider] = status;
      }
      setAccounts(next);
    } catch (err) {
      if (err instanceof SellerApiError && err.status === 401) {
        logout();
        return;
      }
      setError(err instanceof Error ? err.message : 'Failed to load connection status');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [redirectProvider, redirectStatus]);

  const connectStripe = async () => {
    setConnecting('Stripe');
    setError(null);
    try {
      const response = await sellerApi.post<{ authorize_url: string }>('/seller/connect/stripe/start');
      window.location.href = response.authorize_url;
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Failed to start connecting Stripe');
      setConnecting(null);
    }
  };

  const connectPaypal = async () => {
    setConnecting('Paypal');
    setError(null);
    try {
      const response = await sellerApi.post<{ action_url: string }>('/seller/connect/paypal/start');
      window.location.href = response.action_url;
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Failed to start connecting PayPal');
      setConnecting(null);
    }
  };

  const banner = (() => {
    if (!redirectProvider || !redirectStatus) return null;
    const providerName = redirectProvider === 'stripe' ? 'Stripe' : 'PayPal';
    switch (redirectStatus) {
      case 'connected':
        return { kind: 'success', text: `${providerName} connected.` };
      case 'pending':
        return {
          kind: 'cancel',
          text: `${providerName} onboarding isn't complete yet -- finish setting up your account, then come back here.`,
        };
      case 'denied':
        return { kind: 'cancel', text: `${providerName} connection was canceled.` };
      default:
        return { kind: 'cancel', text: `Couldn't connect ${providerName}. Try again.` };
    }
  })();

  return (
    <div>
      <div className="page-header">
        <h1>Payment accounts</h1>
      </div>
      <p className="hint">
        Connect your own Stripe and/or PayPal account so payments for your products settle
        directly to you. This service never sees or stores your account credentials -- only the
        public account id needed to route a payment.
      </p>

      {banner && <p className={banner.kind === 'success' ? 'hint' : 'error-text'}>{banner.text}</p>}
      {error && <p className="error-text">{error}</p>}

      {loading ? (
        <p>Loading…</p>
      ) : (
        <div className="store-grid">
          <div className="card">
            <h2>Stripe</h2>
            <p>
              Status:{' '}
              <span className={`badge badge-${(accounts.Stripe ?? 'not connected').toLowerCase()}`}>
                {accounts.Stripe ?? 'Not connected'}
              </span>
            </p>
            <button disabled={connecting === 'Stripe'} onClick={connectStripe}>
              {connecting === 'Stripe'
                ? 'Redirecting…'
                : accounts.Stripe
                  ? 'Reconnect Stripe'
                  : 'Connect Stripe'}
            </button>
          </div>

          <div className="card">
            <h2>PayPal</h2>
            <p>
              Status:{' '}
              <span className={`badge badge-${(accounts.Paypal ?? 'not connected').toLowerCase()}`}>
                {accounts.Paypal ?? 'Not connected'}
              </span>
            </p>
            <button disabled={connecting === 'Paypal'} onClick={connectPaypal}>
              {connecting === 'Paypal'
                ? 'Redirecting…'
                : accounts.Paypal
                  ? 'Reconnect PayPal'
                  : 'Connect PayPal'}
            </button>
            <p className="hint">Only supports one-time purchases, not subscriptions.</p>
          </div>
        </div>
      )}
    </div>
  );
}
