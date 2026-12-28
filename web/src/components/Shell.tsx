import { ComponentChildren } from 'preact';
import { Link, useLocation, useRoute } from 'wouter-preact';
import { LayoutGrid, LogOut, Moon, Sun, User as UserIcon, Shield, X } from 'lucide-preact';
import { config, theme, toggleTheme, user } from '@/lib/store';
import { toasts, dismiss } from '@/lib/toast';
import { cls, initials } from '@/lib/format';
import { Menu, Button } from './ui';
import { auth } from '@/api/client';

export function NavLink({ href, children, exact, class: c }: { href: string; children: ComponentChildren; exact?: boolean; class?: string }) {
  const [match] = useRoute(exact ? href : href === '/' ? '/' : `${href}/*?`);
  return (
    <Link href={href} class={cls(c, match && 'active')} aria-current={match ? 'page' : undefined}>
      {children}
    </Link>
  );
}

export function Brand() {
  return (
    <Link href="/" class="brand" aria-label={`${config.value.name} home`}>
      <span class="brand-mark" aria-hidden="true">
        {config.value.name.slice(0, 1).toUpperCase() || 'R'}
      </span>
      <span class="brand-name">{config.value.name}</span>
    </Link>
  );
}

export function ThemeToggle() {
  const dark = theme.value === 'dark';
  return (
    <Button variant="ghost" icon aria-label={dark ? 'Switch to light theme' : 'Switch to dark theme'} title={dark ? 'Light theme' : 'Dark theme'} onClick={toggleTheme}>
      {dark ? <Sun /> : <Moon />}
    </Button>
  );
}

export async function signOut() {
  try {
    await auth.logout();
  } catch {
    /* ignore */
  }
  window.location.href = '/auth/login';
}

export function TopBar() {
  const u = user.value;
  const [loc] = useLocation();
  const inServer = loc.startsWith('/server/');
  return (
    <header class="topbar">
      <Brand />
      <nav class="topnav" aria-label="Main">
        <NavLink href="/" class={inServer ? 'active' : undefined} exact>
          <LayoutGrid /> <span>Servers</span>
        </NavLink>
        <NavLink href="/account">
          <UserIcon /> <span>Account</span>
        </NavLink>
        {u?.admin ? (
          <NavLink href="/admin">
            <Shield /> <span>Admin</span>
          </NavLink>
        ) : null}
      </nav>
      <div class="topbar-right">
        <ThemeToggle />
        {u ? (
          <Menu
            trigger={({ toggle, open }) => (
              <button class="btn ghost" style={{ padding: '0 6px' }} aria-haspopup="menu" aria-expanded={open} onClick={toggle} aria-label="Account menu">
                <span class="avatar">{initials(u.username)}</span>
              </button>
            )}
          >
            {(close) => (
              <>
                <div class="menu-label">
                  <div style={{ color: 'var(--text)', fontWeight: 500 }}>{u.username}</div>
                  <div class="truncate">{u.email}</div>
                </div>
                <hr />
                <Link href="/account" onClick={close}>
                  <UserIcon /> Account settings
                </Link>
                {u.admin ? (
                  <Link href="/admin" onClick={close}>
                    <Shield /> Admin area
                  </Link>
                ) : null}
                <hr />
                <button onClick={signOut}>
                  <LogOut /> Sign out
                </button>
              </>
            )}
          </Menu>
        ) : null}
      </div>
    </header>
  );
}

export function Toasts() {
  return (
    <div class="toasts" aria-live="polite">
      {toasts.value.map((t) => (
        <div class={cls('toast', t.kind)} key={t.id} role={t.kind === 'danger' ? 'alert' : 'status'}>
          <div class="grow">{t.text}</div>
          <button class="btn ghost sm icon" aria-label="Dismiss" onClick={() => dismiss(t.id)}>
            <X />
          </button>
        </div>
      ))}
    </div>
  );
}

export interface SideItem {
  href: string;
  label: string;
  icon: any;
  exact?: boolean;
  hidden?: boolean;
}
export function Sidebar({ head, groups }: { head?: ComponentChildren; groups: { label?: string; items: SideItem[] }[] }) {
  return (
    <aside class="sidebar">
      {head}
      <nav class="sidenav sidenav-scroll" aria-label="Section">
        {groups.map((g, i) => {
          const visible = g.items.filter((x) => !x.hidden);
          if (!visible.length) return null;
          return (
            <div class="side-group" key={i}>
              {g.label ? <div class="side-label">{g.label}</div> : null}
              {visible.map((it) => (
                <NavLink href={it.href} exact={it.exact} key={it.href}>
                  <it.icon aria-hidden="true" /> {it.label}
                </NavLink>
              ))}
            </div>
          );
        })}
      </nav>
    </aside>
  );
}
