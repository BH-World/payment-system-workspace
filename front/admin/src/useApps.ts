import { useEffect, useState } from 'react';
import { api, ApiError } from './api';
import { useAuth } from './auth';
import type { App } from './types';

/**
 * Loads the app registry once and exposes an id -> name lookup.
 *
 * Every list in the console shows rows from more than one app, and an app id
 * on its own is an opaque UUID, so each of those pages needs the same
 * mapping. Falls back to the raw id for an app that has since been deleted,
 * rather than rendering a blank cell.
 */
export function useApps() {
  const { logout } = useAuth();
  const [apps, setApps] = useState<App[]>([]);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    let cancelled = false;
    const load = async () => {
      try {
        const data = await api.get<{ apps: App[] }>('/admin/apps');
        if (!cancelled) setApps(data.apps);
      } catch (err) {
        if (err instanceof ApiError && err.status === 401) {
          logout();
          return;
        }
        // Non-fatal: the page's own data is what matters, and appName()
        // degrades to showing the raw id.
      } finally {
        if (!cancelled) setLoading(false);
      }
    };
    load();
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const appName = (appId: string): string => apps.find((app) => app.id === appId)?.name ?? appId;

  return { apps, appName, loading };
}
