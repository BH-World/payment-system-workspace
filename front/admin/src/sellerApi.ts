// Mirrors api.ts's shape exactly, but with its own token store: a seller's
// session and an admin's session must never be conflated -- they're
// different identities with different privileges.

const TOKEN_KEY = 'seller_token';

export function getSellerToken(): string | null {
  return localStorage.getItem(TOKEN_KEY);
}

export function setSellerToken(token: string): void {
  localStorage.setItem(TOKEN_KEY, token);
}

export function clearSellerToken(): void {
  localStorage.removeItem(TOKEN_KEY);
}

export class SellerApiError extends Error {
  status: number;

  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

async function request<T>(path: string, options: RequestInit = {}): Promise<T> {
  const token = getSellerToken();
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
    ...(options.headers as Record<string, string> | undefined),
  };
  if (token) {
    headers.Authorization = `Bearer ${token}`;
  }

  const response = await fetch(`/api${path}`, { ...options, headers });

  if (response.status === 204) {
    return undefined as T;
  }

  const data = await response.json().catch(() => ({}));

  if (!response.ok) {
    throw new SellerApiError(response.status, data.error ?? `Request failed with status ${response.status}`);
  }

  return data as T;
}

export const sellerApi = {
  get: <T>(path: string) => request<T>(path),
  post: <T>(path: string, body?: unknown) =>
    request<T>(path, {
      method: 'POST',
      body: body !== undefined ? JSON.stringify(body) : undefined,
    }),
  put: <T>(path: string, body?: unknown) =>
    request<T>(path, {
      method: 'PUT',
      body: body !== undefined ? JSON.stringify(body) : undefined,
    }),
  delete: <T>(path: string) => request<T>(path, { method: 'DELETE' }),
};
