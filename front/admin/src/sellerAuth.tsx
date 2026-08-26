import { createContext, useContext, useState, type ReactNode } from 'react';
import { Navigate } from 'react-router-dom';
import { sellerApi, clearSellerToken, getSellerToken, setSellerToken, SellerApiError } from './sellerApi';

export interface Seller {
  id: string;
  email: string;
  display_name: string;
  status: 'Active' | 'Disabled';
}

interface SellerAuthContextValue {
  token: string | null;
  seller: Seller | null;
  signup: (email: string, password: string, displayName: string) => Promise<void>;
  login: (email: string, password: string) => Promise<void>;
  logout: () => void;
}

const SellerAuthContext = createContext<SellerAuthContextValue | null>(null);

export function SellerAuthProvider({ children }: { children: ReactNode }) {
  const [token, setTokenState] = useState<string | null>(getSellerToken());
  const [seller, setSeller] = useState<Seller | null>(null);

  const signup = async (email: string, password: string, displayName: string) => {
    const response = await sellerApi.post<{ token: string; seller: Seller }>('/seller/signup', {
      email,
      password,
      display_name: displayName,
    });
    setSellerToken(response.token);
    setTokenState(response.token);
    setSeller(response.seller);
  };

  const login = async (email: string, password: string) => {
    const response = await sellerApi.post<{ token: string; seller: Seller }>('/seller/login', {
      email,
      password,
    });
    setSellerToken(response.token);
    setTokenState(response.token);
    setSeller(response.seller);
  };

  const logout = () => {
    clearSellerToken();
    setTokenState(null);
    setSeller(null);
  };

  return (
    <SellerAuthContext.Provider value={{ token, seller, signup, login, logout }}>
      {children}
    </SellerAuthContext.Provider>
  );
}

export function useSellerAuth(): SellerAuthContextValue {
  const context = useContext(SellerAuthContext);
  if (!context) {
    throw new Error('useSellerAuth must be used within a SellerAuthProvider');
  }
  return context;
}

export function RequireSeller({ children }: { children: ReactNode }) {
  const { token } = useSellerAuth();
  if (!token) {
    return <Navigate to="/seller/login" replace />;
  }
  return <>{children}</>;
}

export function isSellerUnauthorized(error: unknown): error is SellerApiError {
  return error instanceof SellerApiError && error.status === 401;
}
