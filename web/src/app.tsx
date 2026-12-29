import { useEffect } from 'preact/hooks';
import { Route, Switch, Redirect, useLocation } from 'wouter-preact';
import { booted, loadConfig, loadUser, user } from '@/lib/store';
import { setUnauthorizedHandler } from '@/lib/http';
import { lazy } from '@/lib/lazy';
import { assistantVisible, drawer } from '@/lib/assistant';
import { TopBar, Toasts, SectionFade } from '@/components/Shell';
import { Loading, Empty, LinkButton } from '@/components/ui';
import { LoginPage, ForgotPasswordPage, ResetPasswordPage } from '@/pages/auth/AuthPages';
import Dashboard from '@/pages/Dashboard';

const AccountRoutes = lazy(() => import('@/pages/account/AccountRoutes'));
const ServerRoutes = lazy(() => import('@/pages/server/ServerRoutes'));
const AssistantDrawer = lazy(() => import('@/components/assistant/Drawer'));
const AdminRoutes = lazy(() => import('@/pages/admin/AdminRoutes'));

export function NotFound() {
  return (
    <div class="container narrow">
      <Empty title="Page not found">
        <p class="mt-sm">The page you are looking for does not exist or you do not have access to it.</p>
        <div class="mt">
          <LinkButton href="/">Back to servers</LinkButton>
        </div>
      </Empty>
    </div>
  );
}

function RequireAuth({ children }: { children: any }) {
  const [loc] = useLocation();
  if (!user.value) return <Redirect to={`/auth/login${loc && loc !== '/' ? `?next=${encodeURIComponent(loc + location.search)}` : ''}`} replace />;
  return children;
}

function AdminGate() {
  if (!user.value?.admin) return <NotFound />;
  return <AdminRoutes />;
}

export function App() {
  useEffect(() => {
    setUnauthorizedHandler((url) => {
      if (user.peek() && (url.startsWith('/api/client') || url.startsWith('/api/application'))) {
        user.value = null;
      }
    });
    Promise.all([loadConfig(), loadUser()]).finally(() => (booted.value = true));
  }, []);

  // Once the first page is up, fetch the other sections in the background.
  const signedIn = !!user.value;
  const admin = !!user.value?.admin;
  useEffect(() => {
    if (!signedIn) return;
    const t = setTimeout(() => {
      ServerRoutes.preload();
      AccountRoutes.preload();
      if (admin) AdminRoutes.preload();
    }, 800);
    return () => clearTimeout(t);
  }, [signedIn, admin]);

  if (!booted.value) return <Loading label="" />;

  return (
    <>
      <Switch>
        <Route path="/auth/login">{user.value ? <Redirect to="/" replace /> : <LoginPage />}</Route>
        <Route path="/auth/password" component={ForgotPasswordPage} />
        <Route path="/auth/password/reset/:token" component={ResetPasswordPage} />
        <Route>
          <RequireAuth>
            <TopBar />
            <SectionFade>
            <Switch>
              <Route path="/" component={Dashboard} />
              <Route path="/account/*?"><AccountRoutes /></Route>
              <Route path="/server/:id/*?"><ServerRoutes /></Route>
              <Route path="/admin/*?"><AdminGate /></Route>
              <Route component={NotFound} />
            </Switch>
            </SectionFade>
            {drawer.value && assistantVisible() ? <AssistantDrawer /> : null}
          </RequireAuth>
        </Route>
      </Switch>
      <Toasts />
    </>
  );
}
