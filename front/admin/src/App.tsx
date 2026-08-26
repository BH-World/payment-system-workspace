import type { ReactNode } from 'react';
import { BrowserRouter, Link, Navigate, Route, Routes, useLocation } from 'react-router-dom';
import { AuthProvider, RequireAuth, useAuth } from './auth';
import { SellerAuthProvider, RequireSeller, useSellerAuth } from './sellerAuth';
import Apps from './pages/Apps';
import Login from './pages/Login';
import Products from './pages/Products';
import Purchases from './pages/Purchases';
import SellerDashboard from './pages/SellerDashboard';
import SellerLogin from './pages/SellerLogin';
import SellerPayments from './pages/SellerPayments';
import SellerSignup from './pages/SellerSignup';
import SellerStorefront from './pages/SellerStorefront';
import Store from './pages/Store';
import Subscriptions from './pages/Subscriptions';

function NavLink({ to, children }: { to: string; children: ReactNode }) {
  const location = useLocation();
  const active = location.pathname.startsWith(to);
  return (
    <Link to={to} className={active ? 'active' : ''}>
      {children}
    </Link>
  );
}

function Layout({ children }: { children: ReactNode }) {
  const { logout } = useAuth();
  return (
    <div className="app">
      <nav className="nav">
        <span className="brand">hb-world admin</span>
        <NavLink to="/apps">Apps</NavLink>
        <NavLink to="/products">Products</NavLink>
        <NavLink to="/purchases">Purchases</NavLink>
        <NavLink to="/subscriptions">Subscriptions</NavLink>
        <Link to="/store">View store</Link>
        <button className="logout" onClick={logout}>
          Log out
        </button>
      </nav>
      <main className="content">{children}</main>
    </div>
  );
}

function Protected({ children }: { children: ReactNode }) {
  return (
    <RequireAuth>
      <Layout>{children}</Layout>
    </RequireAuth>
  );
}

function SellerLayout({ children }: { children: ReactNode }) {
  const { logout, seller } = useSellerAuth();
  return (
    <div className="app">
      <nav className="nav">
        <span className="brand">{seller?.display_name ?? 'Seller'}</span>
        <NavLink to="/seller/dashboard">Products</NavLink>
        <NavLink to="/seller/payments">Payment accounts</NavLink>
        <button className="logout" onClick={logout}>
          Log out
        </button>
      </nav>
      <main className="content">{children}</main>
    </div>
  );
}

function SellerProtected({ children }: { children: ReactNode }) {
  return (
    <RequireSeller>
      <SellerLayout>{children}</SellerLayout>
    </RequireSeller>
  );
}

export default function App() {
  return (
    <BrowserRouter>
      <AuthProvider>
        <SellerAuthProvider>
          <Routes>
            <Route path="/store" element={<Store />} />
            <Route path="/store/:sellerSlug" element={<SellerStorefront />} />
            <Route path="/login" element={<Login />} />
            <Route path="/signup" element={<SellerSignup />} />
            <Route path="/seller/login" element={<SellerLogin />} />
            <Route
              path="/apps"
              element={
                <Protected>
                  <Apps />
                </Protected>
              }
            />
            <Route
              path="/products"
              element={
                <Protected>
                  <Products />
                </Protected>
              }
            />
            <Route
              path="/purchases"
              element={
                <Protected>
                  <Purchases />
                </Protected>
              }
            />
            <Route
              path="/subscriptions"
              element={
                <Protected>
                  <Subscriptions />
                </Protected>
              }
            />
            <Route
              path="/seller/dashboard"
              element={
                <SellerProtected>
                  <SellerDashboard />
                </SellerProtected>
              }
            />
            <Route
              path="/seller/payments"
              element={
                <SellerProtected>
                  <SellerPayments />
                </SellerProtected>
              }
            />
            <Route path="/" element={<Navigate to="/store" replace />} />
            <Route path="*" element={<Navigate to="/store" replace />} />
          </Routes>
        </SellerAuthProvider>
      </AuthProvider>
    </BrowserRouter>
  );
}
