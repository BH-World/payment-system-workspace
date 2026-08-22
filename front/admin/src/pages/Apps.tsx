import { useEffect, useState, type FormEvent } from 'react';
import { api, ApiError } from '../api';
import { useAuth } from '../auth';
import {
  BUILT_IN_STOREFRONT_APP_ID,
  type App,
  type AppWithSecrets,
  type WebhookDelivery,
} from '../types';

export default function Apps() {
  const { logout } = useAuth();
  const [apps, setApps] = useState<App[]>([]);
  const [deliveries, setDeliveries] = useState<WebhookDelivery[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [showForm, setShowForm] = useState(false);
  const [name, setName] = useState('');
  const [webhookUrl, setWebhookUrl] = useState('');
  const [saving, setSaving] = useState(false);
  // Shown once, right after creation or rotation — the server cannot return
  // these again.
  const [revealed, setRevealed] = useState<AppWithSecrets | null>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editWebhookUrl, setEditWebhookUrl] = useState('');

  const handleError = (err: unknown, fallback: string) => {
    if (err instanceof ApiError && err.status === 401) {
      logout();
      return;
    }
    setError(err instanceof Error ? err.message : fallback);
  };

  const load = async () => {
    setLoading(true);
    setError(null);
    try {
      const [appsData, deliveriesData] = await Promise.all([
        api.get<{ apps: App[] }>('/admin/apps'),
        api.get<{ deliveries: WebhookDelivery[] }>('/admin/webhook-deliveries?limit=25'),
      ]);
      setApps(appsData.apps);
      setDeliveries(deliveriesData.deliveries);
    } catch (err) {
      handleError(err, 'Failed to load apps');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const createApp = async (event: FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setError(null);
    try {
      const created = await api.post<AppWithSecrets>('/admin/apps', {
        name,
        webhook_url: webhookUrl || null,
      });
      setRevealed(created);
      setShowForm(false);
      setName('');
      setWebhookUrl('');
      await load();
    } catch (err) {
      handleError(err, 'Failed to create app');
    } finally {
      setSaving(false);
    }
  };

  const saveWebhookUrl = async (app: App) => {
    setError(null);
    try {
      await api.put(`/admin/apps/${app.id}`, { webhook_url: editWebhookUrl || null });
      setEditingId(null);
      await load();
    } catch (err) {
      handleError(err, 'Failed to update app');
    }
  };

  const toggleStatus = async (app: App) => {
    const next = app.status === 'Active' ? 'Disabled' : 'Active';
    if (!confirm(`Set "${app.name}" to ${next}? A disabled app's API key stops working immediately.`))
      return;
    setError(null);
    try {
      await api.put(`/admin/apps/${app.id}`, { status: next });
      await load();
    } catch (err) {
      handleError(err, 'Failed to update app');
    }
  };

  const rotateKey = async (app: App) => {
    if (!confirm(`Issue a new API key for "${app.name}"? The current key stops working immediately.`))
      return;
    setError(null);
    try {
      const rotated = await api.post<AppWithSecrets>(`/admin/apps/${app.id}/rotate-key`);
      setRevealed(rotated);
      await load();
    } catch (err) {
      handleError(err, 'Failed to rotate key');
    }
  };

  const appName = (appId: string) => apps.find((app) => app.id === appId)?.name ?? appId;

  return (
    <div>
      <div className="page-header">
        <h1>Apps</h1>
        <button onClick={() => setShowForm(true)}>New app</button>
      </div>

      <p className="hint">
        Each app authenticates against <code>/api/v1</code> with its API key (
        <code>X-API-Key</code> header) and only ever sees its own products, purchases and
        subscriptions. All apps sell through this deployment's Stripe and PayPal accounts.
      </p>

      {error && <p className="error-text">{error}</p>}

      {revealed && (
        <div className="card form-card">
          <h2>Credentials for {revealed.name}</h2>
          <p className="hint">
            Copy these now — the API key is stored only as a hash and cannot be shown again.
          </p>
          <label>
            API key
            <input readOnly className="mono" value={revealed.api_key} onFocus={(e) => e.target.select()} />
          </label>
          <label>
            Webhook signing secret
            <input
              readOnly
              className="mono"
              value={revealed.webhook_secret}
              onFocus={(e) => e.target.select()}
            />
            <span className="hint">
              Verify the <code>X-Payment-Signature</code> header with this:{' '}
              <code>HMAC-SHA256(secret, "{'{timestamp}'}.{'{raw body}'}")</code>, hex-encoded.
            </span>
          </label>
          <div className="form-actions">
            <button type="button" onClick={() => setRevealed(null)}>
              I've saved them
            </button>
          </div>
        </div>
      )}

      {showForm && (
        <form className="card form-card" onSubmit={createApp}>
          <h2>New app</h2>
          <label>
            Name
            <input required value={name} onChange={(e) => setName(e.target.value)} />
          </label>
          <label>
            Webhook URL (optional)
            <input
              type="url"
              placeholder="https://example.com/webhooks/payments"
              value={webhookUrl}
              onChange={(e) => setWebhookUrl(e.target.value)}
            />
            <span className="hint">
              Leave blank to have the app poll the purchase endpoints instead of receiving pushed
              events.
            </span>
          </label>
          <div className="form-actions">
            <button type="submit" disabled={saving}>
              {saving ? 'Creating…' : 'Create'}
            </button>
            <button type="button" className="secondary" onClick={() => setShowForm(false)}>
              Cancel
            </button>
          </div>
        </form>
      )}

      {loading ? (
        <p>Loading…</p>
      ) : (
        <>
          <table className="table">
            <thead>
              <tr>
                <th>Name</th>
                <th>App ID</th>
                <th>API key</th>
                <th>Webhook URL</th>
                <th>Status</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              {apps.map((app) => {
                const isBuiltIn = app.id === BUILT_IN_STOREFRONT_APP_ID;
                return (
                  <tr key={app.id}>
                    <td>{app.name}</td>
                    <td className="mono">{app.id}</td>
                    <td className="mono">{isBuiltIn ? '—' : `${app.api_key_prefix}…`}</td>
                    <td>
                      {editingId === app.id ? (
                        <input
                          type="url"
                          value={editWebhookUrl}
                          onChange={(e) => setEditWebhookUrl(e.target.value)}
                          placeholder="https://…"
                        />
                      ) : (
                        app.webhook_url ?? <span className="hint">none (polling only)</span>
                      )}
                    </td>
                    <td>
                      <span className={`badge badge-${app.status.toLowerCase()}`}>{app.status}</span>
                    </td>
                    <td className="table-actions">
                      {editingId === app.id ? (
                        <>
                          <button className="secondary" onClick={() => saveWebhookUrl(app)}>
                            Save
                          </button>
                          <button className="secondary" onClick={() => setEditingId(null)}>
                            Cancel
                          </button>
                        </>
                      ) : (
                        <>
                          <button
                            className="secondary"
                            onClick={() => {
                              setEditingId(app.id);
                              setEditWebhookUrl(app.webhook_url ?? '');
                            }}
                          >
                            Webhook
                          </button>
                          {!isBuiltIn && (
                            <>
                              <button className="secondary" onClick={() => rotateKey(app)}>
                                Rotate key
                              </button>
                              <button className="secondary" onClick={() => toggleStatus(app)}>
                                {app.status === 'Active' ? 'Disable' : 'Enable'}
                              </button>
                            </>
                          )}
                        </>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>

          <div className="page-header">
            <h2>Recent webhook deliveries</h2>
          </div>
          <table className="table">
            <thead>
              <tr>
                <th>App</th>
                <th>Event</th>
                <th>Status</th>
                <th>Attempts</th>
                <th>Last error</th>
                <th>Created</th>
              </tr>
            </thead>
            <tbody>
              {deliveries.map((delivery) => (
                <tr key={delivery.id}>
                  <td>{appName(delivery.app_id)}</td>
                  <td className="mono">{delivery.event_type}</td>
                  <td>
                    <span className={`badge badge-${delivery.status}`}>{delivery.status}</span>
                  </td>
                  <td>{delivery.attempts}</td>
                  <td>{delivery.last_error ?? '—'}</td>
                  <td>{new Date(delivery.created_at).toLocaleString()}</td>
                </tr>
              ))}
              {deliveries.length === 0 && (
                <tr>
                  <td colSpan={6}>No webhook deliveries yet.</td>
                </tr>
              )}
            </tbody>
          </table>
        </>
      )}
    </div>
  );
}
