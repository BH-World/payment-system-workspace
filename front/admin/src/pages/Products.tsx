import { useEffect, useState, type FormEvent } from 'react';
import { api, ApiError } from '../api';
import { useAuth } from '../auth';
import { useApps } from '../useApps';
import { BUILT_IN_STOREFRONT_APP_ID } from '../types';
import type { BillingInterval, CreateProductInput, Product, ProductKind } from '../types';

interface FormState {
  app_id: string;
  name: string;
  description: string;
  price: string;
  currency: string;
  stock_quantity: string;
  image_url: string;
  kind: ProductKind;
  billing_interval: BillingInterval;
  billing_interval_count: string;
  stripe_enabled: boolean;
  paypal_enabled: boolean;
  paypal_plan_id: string;
}

const emptyForm: FormState = {
  app_id: BUILT_IN_STOREFRONT_APP_ID,
  name: '',
  description: '',
  price: '',
  currency: 'usd',
  stock_quantity: '',
  image_url: '',
  kind: 'OneTime',
  billing_interval: 'Month',
  billing_interval_count: '1',
  stripe_enabled: true,
  paypal_enabled: false,
  paypal_plan_id: '',
};

function toFormState(product: Product): FormState {
  return {
    app_id: product.app_id,
    name: product.name,
    description: product.description ?? '',
    price: String(product.price),
    currency: product.currency,
    stock_quantity: product.stock_quantity === null ? '' : String(product.stock_quantity),
    image_url: product.image_url ?? '',
    kind: product.kind,
    billing_interval: product.billing_interval ?? 'Month',
    billing_interval_count: String(product.billing_interval_count),
    stripe_enabled: product.stripe_enabled,
    paypal_enabled: product.paypal_enabled,
    paypal_plan_id: product.paypal_plan_id ?? '',
  };
}

export default function Products() {
  const { logout } = useAuth();
  const { apps, appName } = useApps();
  const [products, setProducts] = useState<Product[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [showForm, setShowForm] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [form, setForm] = useState<FormState>(emptyForm);
  const [saving, setSaving] = useState(false);
  const [appFilter, setAppFilter] = useState('');

  const load = async () => {
    setLoading(true);
    setError(null);
    try {
      const query = appFilter ? `?app_id=${appFilter}` : '';
      const data = await api.get<{ products: Product[] }>(`/admin/products${query}`);
      setProducts(data.products);
    } catch (err) {
      if (err instanceof ApiError && err.status === 401) {
        logout();
        return;
      }
      setError(err instanceof Error ? err.message : 'Failed to load products');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [appFilter]);

  const openCreateForm = () => {
    setEditingId(null);
    setForm(emptyForm);
    setShowForm(true);
  };

  const openEditForm = (product: Product) => {
    setEditingId(product.id);
    setForm(toFormState(product));
    setShowForm(true);
  };

  const onSubmit = async (event: FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setError(null);
    try {
      if (editingId) {
        await api.put(`/products/${editingId}`, {
          name: form.name,
          description: form.description || null,
          price: Number(form.price),
          currency: form.currency,
          stock_quantity: form.stock_quantity === '' ? null : Number(form.stock_quantity),
          image_url: form.image_url || null,
          stripe_enabled: form.stripe_enabled,
          paypal_enabled: form.paypal_enabled,
          paypal_plan_id: form.paypal_plan_id || null,
        });
      } else {
        const body: CreateProductInput = {
          app_id: form.app_id,
          name: form.name,
          description: form.description || null,
          price: Number(form.price),
          currency: form.currency,
          stock_quantity: form.stock_quantity === '' ? null : Number(form.stock_quantity),
          image_url: form.image_url || null,
          kind: form.kind,
          billing_interval: form.kind === 'Recurring' ? form.billing_interval : null,
          billing_interval_count: form.kind === 'Recurring' ? Number(form.billing_interval_count) : null,
          stripe_enabled: form.stripe_enabled,
          paypal_enabled: form.paypal_enabled,
          paypal_plan_id: form.paypal_plan_id || null,
        };
        await api.post('/products', body);
      }
      setShowForm(false);
      await load();
    } catch (err) {
      if (err instanceof ApiError && err.status === 401) {
        logout();
        return;
      }
      setError(err instanceof Error ? err.message : 'Failed to save product');
    } finally {
      setSaving(false);
    }
  };

  const archive = async (product: Product) => {
    if (!confirm(`Archive "${product.name}"?`)) return;
    try {
      await api.delete(`/products/${product.id}`);
      await load();
    } catch (err) {
      if (err instanceof ApiError && err.status === 401) {
        logout();
        return;
      }
      setError(err instanceof Error ? err.message : 'Failed to archive product');
    }
  };

  return (
    <div>
      <div className="page-header">
        <h1>Products</h1>
        <button onClick={openCreateForm}>New product</button>
      </div>

      <div className="filters">
        <label>
          App
          <select value={appFilter} onChange={(e) => setAppFilter(e.target.value)}>
            <option value="">All</option>
            {apps.map((app) => (
              <option key={app.id} value={app.id}>
                {app.name}
              </option>
            ))}
          </select>
        </label>
      </div>

      {error && <p className="error-text">{error}</p>}

      {showForm && (
        <form className="card form-card" onSubmit={onSubmit}>
          <h2>{editingId ? 'Edit product' : 'New product'}</h2>

          <label>
            App
            <select
              required
              disabled={editingId !== null}
              value={form.app_id}
              onChange={(e) => setForm({ ...form, app_id: e.target.value })}
            >
              {apps.map((app) => (
                <option key={app.id} value={app.id}>
                  {app.name}
                </option>
              ))}
            </select>
            {editingId === null && (
              <span className="hint">
                Only this app will be able to list or sell the product.
              </span>
            )}
          </label>

          <label>
            Name
            <input
              required
              value={form.name}
              onChange={(e) => setForm({ ...form, name: e.target.value })}
            />
          </label>

          <label>
            Description
            <textarea
              value={form.description}
              onChange={(e) => setForm({ ...form, description: e.target.value })}
            />
          </label>

          <div className="form-row">
            <label>
              Price (cents)
              <input
                required
                type="number"
                min={1}
                value={form.price}
                onChange={(e) => setForm({ ...form, price: e.target.value })}
              />
            </label>
            <label>
              Currency
              <input
                required
                value={form.currency}
                onChange={(e) => setForm({ ...form, currency: e.target.value })}
              />
            </label>
            <label>
              Stock (blank = unlimited)
              <input
                type="number"
                min={0}
                value={form.stock_quantity}
                onChange={(e) => setForm({ ...form, stock_quantity: e.target.value })}
              />
            </label>
          </div>

          <label>
            Image URL
            <input
              value={form.image_url}
              onChange={(e) => setForm({ ...form, image_url: e.target.value })}
            />
          </label>

          <label>
            Kind
            <select
              disabled={editingId !== null}
              value={form.kind}
              onChange={(e) => setForm({ ...form, kind: e.target.value as ProductKind })}
            >
              <option value="OneTime">One-time purchase</option>
              <option value="Recurring">Recurring subscription</option>
            </select>
          </label>
          {editingId !== null && (
            <p className="hint">Kind and billing interval can't be changed after creation.</p>
          )}

          {form.kind === 'Recurring' && (
            <div className="form-row">
              <label>
                Billing interval
                <select
                  disabled={editingId !== null}
                  value={form.billing_interval}
                  onChange={(e) =>
                    setForm({ ...form, billing_interval: e.target.value as BillingInterval })
                  }
                >
                  <option value="Month">Monthly</option>
                  <option value="Year">Yearly</option>
                </select>
              </label>
              <label>
                Interval count
                <input
                  disabled={editingId !== null}
                  type="number"
                  min={1}
                  value={form.billing_interval_count}
                  onChange={(e) => setForm({ ...form, billing_interval_count: e.target.value })}
                />
              </label>
            </div>
          )}

          <div className="form-row">
            <label className="checkbox-label">
              <input
                type="checkbox"
                checked={form.stripe_enabled}
                onChange={(e) => setForm({ ...form, stripe_enabled: e.target.checked })}
              />
              Enable Stripe
            </label>
            <label className="checkbox-label">
              <input
                type="checkbox"
                checked={form.paypal_enabled}
                onChange={(e) => setForm({ ...form, paypal_enabled: e.target.checked })}
              />
              Enable PayPal
            </label>
          </div>

          {form.paypal_enabled && form.kind === 'Recurring' && (
            <label>
              PayPal billing plan id
              <input
                required
                placeholder="P-XXXXXXXXXXXXXXXXXXXX"
                value={form.paypal_plan_id}
                onChange={(e) => setForm({ ...form, paypal_plan_id: e.target.value })}
              />
              <span className="hint">
                PayPal has no dynamic pricing — create the billing plan in the PayPal
                dashboard/API first and paste its id here.
              </span>
            </label>
          )}

          <div className="form-actions">
            <button type="submit" disabled={saving}>
              {saving ? 'Saving…' : 'Save'}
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
        <table className="table">
          <thead>
            <tr>
              <th>Name</th>
              <th>App</th>
              <th>Kind</th>
              <th>Price</th>
              <th>Stock</th>
              <th>Status</th>
              <th>Providers</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {products.map((product) => (
              <tr key={product.id}>
                <td>{product.name}</td>
                <td>{appName(product.app_id)}</td>
                <td>
                  {product.kind === 'Recurring'
                    ? `Recurring (${product.billing_interval_count}x/${product.billing_interval ?? 'Month'})`
                    : 'One-time'}
                </td>
                <td>
                  {(product.price / 100).toFixed(2)} {product.currency.toUpperCase()}
                </td>
                <td>{product.stock_quantity === null ? 'Unlimited' : product.stock_quantity}</td>
                <td>
                  <span className={`badge badge-${product.status.toLowerCase()}`}>{product.status}</span>
                </td>
                <td>
                  {product.stripe_enabled && <span className="badge">Stripe</span>}{' '}
                  {product.paypal_enabled && <span className="badge">PayPal</span>}
                </td>
                <td className="table-actions">
                  <button className="secondary" onClick={() => openEditForm(product)}>
                    Edit
                  </button>
                  {product.status !== 'Archived' && (
                    <button className="secondary" onClick={() => archive(product)}>
                      Archive
                    </button>
                  )}
                </td>
              </tr>
            ))}
            {products.length === 0 && (
              <tr>
                <td colSpan={8}>No products yet.</td>
              </tr>
            )}
          </tbody>
        </table>
      )}
    </div>
  );
}
