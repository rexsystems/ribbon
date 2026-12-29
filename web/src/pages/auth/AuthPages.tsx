import { useState } from 'preact/hooks';
import { Link, useLocation, useSearch, useParams } from 'wouter-preact';
import { ThemeToggle } from '@/components/Shell';
import { Mark, Wordmark } from '@/components/Logo';
import { Alert, Button, ErrorBlock, Input, useForm } from '@/components/ui';
import { auth } from '@/api/client';
import { config, loadUser, setUserFromLogin } from '@/lib/store';
import { recaptchaToken } from '@/lib/recaptcha';
import { useTitle } from '@/lib/hooks';
import { look } from '@/lib/look';

function AuthFrame({ children }: { children: any }) {
  const { loginTitle, loginText, footer } = look.value;
  return (
    <div class="auth-wrap">
      <div class="auth-corner">
        <ThemeToggle />
      </div>
      <div class="auth-card">
        <div class="auth-brand">
          <Mark size={144} class="auth-mark" />
          <Wordmark />
        </div>
        {loginTitle || loginText ? (
          <div class="auth-intro">
            {loginTitle ? <h1>{loginTitle}</h1> : null}
            {loginText ? <p>{loginText}</p> : null}
          </div>
        ) : null}
        <div class="panel">
          <div class="panel-body">{children}</div>
        </div>
        <div class="auth-foot">
          {footer || `${config.value.name}${config.value.version ? ` · v${config.value.version}` : ''}`}
        </div>
      </div>
    </div>
  );
}

function safeNext(n: string | null): string {
  if (!n || !n.startsWith('/') || n.startsWith('//') || n.startsWith('/auth')) return '/';
  return n;
}

export function LoginPage() {
  useTitle('Sign in');
  const [, navigate] = useLocation();
  const search = new URLSearchParams(useSearch());
  const next = safeNext(search.get('next'));
  const [token, setToken] = useState<string | null>(null);
  const [recovery, setRecovery] = useState(false);
  const f = useForm({ user: '', password: '', code: '' });

  const finish = async (data: { intended?: string; user?: any }) => {
    setUserFromLogin(data.user);
    await loadUser();
    navigate(next !== '/' ? next : safeNext(data.intended ? new URL(data.intended, location.origin).pathname : '/'), { replace: true });
  };

  const onLogin = f.submit(async (v) => {
    const captcha = await recaptchaToken();
    const res = await auth.login(v.user.trim(), v.password, captcha);
    if (res.data.complete) return finish(res.data);
    setToken(res.data.confirmation_token || '');
  });
  const onCheckpoint = f.submit(async (v) => {
    const res = await auth.checkpoint(token!, v.code.trim(), recovery);
    await finish(res.data);
  });

  if (token !== null) {
    return (
      <AuthFrame>
        <form class="stack" onSubmit={onCheckpoint}>
          <div>
            <h1>Two-factor authentication</h1>
            <p class="muted small">
              {recovery ? 'Enter one of the recovery tokens you saved when you turned on two-factor authentication.' : 'Enter the 6-digit code from your authenticator app.'}
            </p>
          </div>
          <ErrorBlock error={f.error} />
          <Input
            label={recovery ? 'Recovery token' : 'Authentication code'}
            value={f.values.code}
            onValue={f.set('code')}
            inputMode={recovery ? 'text' : 'numeric'}
            autoComplete="one-time-code"
            autoFocus
            mono
            required
            maxLength={recovery ? 64 : 6}
          />
          <Button type="submit" variant="primary" block loading={f.busy}>
            Verify
          </Button>
          <div class="spread small">
            <button
              type="button"
              class="btn ghost sm"
              onClick={() => {
                setRecovery(!recovery);
                f.set('code')('');
              }}
            >
              {recovery ? 'Use an authentication code' : 'Use a recovery token'}
            </button>
            <button
              type="button"
              class="btn ghost sm"
              onClick={() => {
                setToken(null);
                f.set('code')('');
                f.setError(null);
              }}
            >
              Back to sign in
            </button>
          </div>
        </form>
      </AuthFrame>
    );
  }

  return (
    <AuthFrame>
      <form class="stack" onSubmit={onLogin}>
        <div>
          <h1>Sign in</h1>
          <p class="muted small">Use your username or email address.</p>
        </div>
        <ErrorBlock error={f.error} />
        <Input label="Username or email" value={f.values.user} onValue={f.set('user')} autoComplete="username" autoFocus required name="user" />
        <Input
          label={
            <span class="spread">
              Password
              <Link href="/auth/password" class="small" style={{ fontWeight: 400 }}>
                Forgot password?
              </Link>
            </span>
          }
          type="password"
          value={f.values.password}
          onValue={f.set('password')}
          autoComplete="current-password"
          required
          name="password"
        />
        <Button type="submit" variant="primary" block loading={f.busy}>
          Sign in
        </Button>
      </form>
    </AuthFrame>
  );
}

export function ForgotPasswordPage() {
  useTitle('Reset password');
  const [sent, setSent] = useState<string | null>(null);
  const f = useForm({ email: '' });
  const onSubmit = f.submit(async (v) => {
    const captcha = await recaptchaToken();
    const res = await auth.forgot(v.email.trim(), captcha);
    setSent(res?.status || 'If that email is registered, a reset link is on its way.');
  });
  return (
    <AuthFrame>
      <form class="stack" onSubmit={onSubmit}>
        <div>
          <h1>Reset your password</h1>
          <p class="muted small">We will email you a link to choose a new password.</p>
        </div>
        {sent ? <Alert kind="ok">{sent}</Alert> : null}
        <ErrorBlock error={f.error} />
        <Input label="Email" type="email" value={f.values.email} onValue={f.set('email')} error={f.errors.email} autoComplete="email" autoFocus required />
        <Button type="submit" variant="primary" block loading={f.busy}>
          Send reset link
        </Button>
        <div class="center small">
          <Link href="/auth/login">Back to sign in</Link>
        </div>
      </form>
    </AuthFrame>
  );
}

export function ResetPasswordPage() {
  useTitle('Choose a new password');
  const { token } = useParams<{ token: string }>();
  const [, navigate] = useLocation();
  const email = new URLSearchParams(useSearch()).get('email') || '';
  const f = useForm({ email, password: '', confirm: '' });
  const onSubmit = f.submit(async (v) => {
    if (v.password !== v.confirm) {
      f.setErrors({ password_confirmation: 'The passwords do not match.' });
      return;
    }
    const res = await auth.reset(token, v.email, v.password, v.confirm);
    if (res?.send_to_login === false && res.redirect_to) {
      window.location.href = res.redirect_to;
      return;
    }
    navigate('/auth/login', { replace: true });
  });
  return (
    <AuthFrame>
      <form class="stack" onSubmit={onSubmit}>
        <div>
          <h1>Choose a new password</h1>
          <p class="muted small">Passwords must be at least 8 characters.</p>
        </div>
        <ErrorBlock error={f.error} />
        <Input label="Email" type="email" value={f.values.email} onValue={f.set('email')} error={f.errors.email} required autoComplete="email" />
        <Input label="New password" type="password" value={f.values.password} onValue={f.set('password')} error={f.errors.password} required autoComplete="new-password" minLength={8} />
        <Input label="Confirm password" type="password" value={f.values.confirm} onValue={f.set('confirm')} error={f.errors.password_confirmation} required autoComplete="new-password" />
        <Button type="submit" variant="primary" block loading={f.busy}>
          Reset password
        </Button>
      </form>
    </AuthFrame>
  );
}
