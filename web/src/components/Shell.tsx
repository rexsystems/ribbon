import { ComponentChildren } from 'preact';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import { Link, useLocation, useRoute } from 'wouter-preact';
import { Bell, ChevronsUpDown, KeyRound, LayoutGrid, LogOut, Moon, Search, Sun, User as UserIcon, Shield, X, History, Fingerprint, HardDrive, Check, CircleAlert, Info, Sparkles } from 'lucide-preact';
import { config, theme, toggleTheme, user } from '@/lib/store';
import { toasts, dismiss } from '@/lib/toast';
import { ago, cls, initials } from '@/lib/format';
import { md5 } from '@/lib/md5';
import { assistantVisible, drawer, toggleDrawer } from '@/lib/assistant';
import { useEnterOn, usePageMotion } from '@/lib/motion';
import { look } from '@/lib/look';
import { serverIndex, loadServerIndex, powerStates, refreshPowerStates, nodeHealth, refreshNodeHealth, currentServer } from '@/lib/servers';
import { Menu, Button } from './ui';
import { Mark, Wordmark } from './Logo';
import { CommandPalette, openPalette, primaryAddress } from './CommandPalette';
import { stateKind } from './status';
import { auth, activity, ActivityLog } from '@/api/client';

export function NavLink({ href, children, exact, class: c }: { href: string; children: ComponentChildren; exact?: boolean; class?: string }) {
  const [match] = useRoute(exact ? href : href === '/' ? '/' : `${href}/*?`);
  return (
    <Link href={href} class={cls(c, match && 'active')} aria-current={match ? 'page' : undefined}>
      {children}
    </Link>
  );
}

export function Brand({ size = 30 }: { size?: number }) {
  return (
    <Link href="/" class="brand" aria-label={`${config.value.name} home`}>
      <Mark size={size} />
      <Wordmark />
    </Link>
  );
}

/** The message set in the theme studio, on top of every page until it is closed. */
export function SiteNotice() {
  const { notice, noticeKind, noticeLink } = look.value;
  const [closed, setClosed] = useState(() => localStorage.getItem('rx-notice'));
  const shown = !!notice && closed !== notice;
  const strip = useRef<HTMLDivElement>(null);
  // It scrolls away with the page: --notice is how much of it is in view, for what is fixed under the top bar.
  useLayoutEffect(() => {
    const el = strip.current;
    if (!shown || !el) return;
    const root = document.documentElement;
    let last = -1;
    const measure = () => {
      const height = Math.max(0, el.getBoundingClientRect().bottom);
      if (height !== last) root.style.setProperty('--notice', `${(last = height)}px`);
    };
    measure();
    const size = new ResizeObserver(measure);
    size.observe(el);
    addEventListener('scroll', measure, { passive: true });
    return () => {
      size.disconnect();
      removeEventListener('scroll', measure);
      root.style.removeProperty('--notice');
    };
  }, [shown]);
  if (!shown) return null;
  const close = () => {
    localStorage.setItem('rx-notice', notice);
    setClosed(notice);
  };
  return (
    <div class={cls('site-notice', noticeKind)} role="status" ref={strip}>
      <span>
        {notice}{' '}
        {noticeLink ? (
          <a href={noticeLink} target="_blank" rel="noreferrer">
            Read more
          </a>
        ) : null}
      </span>
      <Button size="sm" variant="ghost" icon aria-label="Dismiss" onClick={close}>
        <X />
      </Button>
    </div>
  );
}

export function ThemeToggle() {
  if (look.value.mode !== 'any') return null;
  const dark = theme.value === 'dark';
  return (
    <Button variant="ghost" icon class="bar-btn theme-btn" aria-label={dark ? 'Switch to light theme' : 'Switch to dark theme'} title={dark ? 'Light theme' : 'Dark theme'} onClick={toggleTheme}>
      <span class="theme-icon" key={theme.value}>
        {dark ? <Sun /> : <Moon />}
      </span>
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

const isMac = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

// ---------- avatar ----------
export function Avatar({ email, name, size = 30 }: { email?: string; name: string; size?: number }) {
  const [failed, setFailed] = useState(false);
  const url = useMemo(() => (email ? `https://gravatar.com/avatar/${md5(email.trim().toLowerCase())}?d=identicon&s=${size * 2}` : null), [email, size]);
  return (
    <span class="avatar" style={{ width: size, height: size, fontSize: Math.round(size * 0.36) }}>
      <span aria-hidden="true">{initials(name)}</span>
      {url && !failed ? (
        <img src={url} alt="" width={size} height={size} referrerpolicy="no-referrer" onError={() => setFailed(true)} onLoad={(e) => (e.currentTarget as HTMLImageElement).classList.add('loaded')} />
      ) : null}
    </span>
  );
}

// ---------- server switcher ----------
function ServerSwitcher({ id, sub }: { id: string; sub: string }) {
  const [, navigate] = useLocation();
  const [q, setQ] = useState('');
  const cur = currentServer.value;
  const fromIndex = serverIndex.value?.find((s) => s.identifier === id);
  const name = (cur?.id === id ? cur.name : fromIndex?.name) || id;
  const state = powerStates.value[id]?.state;
  // Keep the section (files, backups, ...) when switching, but not deep links inside it.
  const section = sub.split('/').filter(Boolean)[0];
  const target = (sid: string) => `/server/${sid}${section ? `/${section}` : ''}`;
  const list = (serverIndex.value || []).filter((s) => !q || `${s.name} ${s.identifier} ${s.node}`.toLowerCase().includes(q.toLowerCase()));
  return (
    <Menu
      align="left"
      panelClass="switcher-menu"
      trigger={({ toggle, open }) => (
        <button
          class={cls('switcher', open && 'open')}
          aria-haspopup="menu"
          aria-expanded={open}
          onClick={() => {
            if (!open) (setQ(''), loadServerIndex());
            toggle();
          }}
          title="Switch server"
        >
          <span class={cls('dot', stateKind(state))} aria-hidden="true" />
          <span class="truncate">{name}</span>
          <ChevronsUpDown aria-hidden="true" />
        </button>
      )}
    >
      {(close) => (
        <>
          <div class="menu-search">
            <Search aria-hidden="true" />
            <input value={q} onInput={(e) => setQ((e.target as HTMLInputElement).value)} placeholder="Find a server" aria-label="Find a server" autoFocus />
          </div>
          <div class="menu-scroll">
            {serverIndex.value === null ? <div class="menu-label">Loading…</div> : !list.length ? <div class="menu-label">No servers match.</div> : null}
            {list.map((s) => (
              <button
                key={s.identifier}
                class={cls('switcher-item', s.identifier === id && 'current')}
                onClick={() => {
                  close();
                  if (s.identifier !== id) navigate(target(s.identifier));
                }}
              >
                <span class={cls('dot', stateKind(powerStates.value[s.identifier]?.state))} aria-hidden="true" />
                <span class="grow" style={{ minWidth: 0 }}>
                  <span class="truncate" style={{ display: 'block' }}>
                    {s.name}
                  </span>
                  <span class="switcher-sub truncate mono">{primaryAddress(s) || s.identifier}</span>
                </span>
                {s.identifier === id ? <Check aria-hidden="true" /> : null}
              </button>
            ))}
          </div>
          <hr />
          <Link href="/" onClick={close}>
            <LayoutGrid /> All servers
          </Link>
        </>
      )}
    </Menu>
  );
}

// ---------- status ----------
function StatusCluster() {
  const list = serverIndex.value;
  const states = powerStates.value;
  const nh = nodeHealth.value;
  if (!list) return <div class="status-cluster" aria-hidden="true" />;
  const running = list.filter((s) => states[s.identifier]?.state === 'running').length;
  const nodesOk = nh && nh.online === nh.total;
  return (
    <div class="status-cluster">
      <Link href="/" class="status-pill" title={`${running} of ${list.length} servers running`}>
        <span class={cls('dot', running ? 'ok' : undefined)} aria-hidden="true" />
        <span class="tabular">
          <b>{running}</b>
          <span class="faint">/{list.length}</span>
        </span>
        <span class="status-pill-label">running</span>
      </Link>
      {nh && nh.total > 0 ? (
        <Link href="/admin/nodes" class="status-pill" title={`${nh.online} of ${nh.total} nodes online`}>
          <HardDrive aria-hidden="true" class={nodesOk ? 'ok' : 'danger'} />
          <span class="tabular">
            <b>{nh.online}</b>
            <span class="faint">/{nh.total}</span>
          </span>
          <span class="status-pill-label">nodes</span>
        </Link>
      ) : null}
    </div>
  );
}

// ---------- activity ----------
const SEEN_KEY = 'rx-activity-seen';
function eventTitle(ev: string): string {
  const i = ev.indexOf(':');
  const words = (i >= 0 ? ev.slice(i + 1) : ev).replace(/[._-]+/g, ' ').trim();
  return words.charAt(0).toUpperCase() + words.slice(1);
}
function eventScope(ev: string): string {
  const i = ev.indexOf(':');
  return i >= 0 ? ev.slice(0, i) : '';
}

function ActivityMenu() {
  const [items, setItems] = useState<ActivityLog[] | null>(null);
  const [err, setErr] = useState(false);
  const [unread, setUnread] = useState(false);
  const load = () =>
    activity({}, { page: 1 })
      .then((r) => {
        setItems(r.items.slice(0, 8));
        setErr(false);
        const latest = r.items[0]?.timestamp;
        const seen = localStorage.getItem(SEEN_KEY);
        setUnread(!!latest && (!seen || new Date(latest) > new Date(seen)));
        return latest;
      })
      .catch(() => {
        setErr(true);
        return undefined;
      });
  useEffect(() => {
    load();
  }, []);
  const markSeen = (latest?: string) => {
    if (!latest) return;
    try {
      localStorage.setItem(SEEN_KEY, latest);
    } catch {
      /* private mode */
    }
    setUnread(false);
  };
  return (
    <Menu
      panelClass="activity-menu"
      trigger={({ toggle, open }) => (
        <button
          class={cls('btn ghost icon bar-btn', open && 'pressed')}
          aria-haspopup="menu"
          aria-expanded={open}
          aria-label={unread ? 'Recent activity, new entries' : 'Recent activity'}
          title="Recent activity"
          onClick={() => {
            if (!open) load().then(markSeen);
            toggle();
          }}
        >
          <Bell />
          {unread ? <span class="unread" aria-hidden="true" /> : null}
        </button>
      )}
    >
      {(close) => (
        <>
          <div class="menu-head">
            <span>Recent activity</span>
            <Link href="/account/activity" onClick={close} class="menu-head-link">
              View all
            </Link>
          </div>
          <div class="menu-scroll">
            {err ? (
              <div class="menu-label">Activity is not available right now.</div>
            ) : items === null ? (
              <div class="menu-skel">
                {[0, 1, 2].map((i) => (
                  <div class="skeleton" key={i} style={{ height: 34 }} />
                ))}
              </div>
            ) : !items.length ? (
              <div class="menu-label">Nothing here yet.</div>
            ) : (
              <ul class="activity-feed">
                {items.map((log) => (
                  <li key={log.id}>
                    <span class="feed-dot" aria-hidden="true" />
                    <div class="grow" style={{ minWidth: 0 }}>
                      <div class="feed-title truncate">{eventTitle(log.event)}</div>
                      <div class="feed-meta">
                        {eventScope(log.event) ? <span class="feed-scope">{eventScope(log.event)}</span> : null}
                        {log.ip ? <span class="mono">{log.ip}</span> : null}
                        {log.is_api ? <span>API</span> : null}
                      </div>
                    </div>
                    <time class="feed-time" dateTime={log.timestamp} title={new Date(log.timestamp).toLocaleString()}>
                      {ago(log.timestamp)}
                    </time>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </>
      )}
    </Menu>
  );
}

// ---------- account ----------
function AccountMenu() {
  const u = user.value!;
  const full = [u.first_name, u.last_name].filter(Boolean).join(' ');
  return (
    <Menu
      panelClass="account-menu"
      trigger={({ toggle, open }) => (
        <button class={cls('avatar-btn', open && 'open')} aria-haspopup="menu" aria-expanded={open} onClick={toggle} aria-label="Account menu">
          <Avatar email={u.email} name={full || u.username} size={32} />
        </button>
      )}
    >
      {(close) => (
        <>
          <div class="account-head">
            <Avatar email={u.email} name={full || u.username} size={40} />
            <div class="grow" style={{ minWidth: 0 }}>
              <div class="account-name">
                <span class="truncate">{full || u.username}</span>
                {u.admin ? <span class="badge accent">Admin</span> : null}
              </div>
              <div class="account-email truncate">{u.email}</div>
            </div>
          </div>
          <hr />
          <Link href="/account" onClick={close}>
            <UserIcon /> Account settings
          </Link>
          <Link href="/account/api" onClick={close}>
            <KeyRound /> API keys
          </Link>
          <Link href="/account/ssh" onClick={close}>
            <Fingerprint /> SSH keys
          </Link>
          <Link href="/account/activity" onClick={close}>
            <History /> Activity log
          </Link>
          {u.admin ? (
            <>
              <hr />
              <Link href="/admin" onClick={close}>
                <Shield /> Admin area
              </Link>
            </>
          ) : null}
          <hr />
          {look.value.mode === 'any' ? (
          <button
            onClick={() => {
              close();
              toggleTheme();
            }}
          >
            {theme.value === 'dark' ? <Sun /> : <Moon />} {theme.value === 'dark' ? 'Light theme' : 'Dark theme'}
          </button>
          ) : null}
          <button onClick={signOut}>
            <LogOut /> Sign out
          </button>
        </>
      )}
    </Menu>
  );
}

export function TopBar() {
  const u = user.value;
  const [loc] = useLocation();
  const m = loc.match(/^\/server\/([^/]+)(.*)$/);

  useEffect(() => {
    let alive = true;
    const tick = async () => {
      await loadServerIndex();
      if (!alive) return;
      refreshPowerStates();
      refreshNodeHealth();
    };
    tick();
    const t = setInterval(tick, 60_000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, []);

  return (
    <>
      <SiteNotice />
      <header class="topbar">
        <div class="topbar-left">
          <Brand />
          <span class="topbar-sep" aria-hidden="true" />
          <nav class="topnav" aria-label="Main">
            <NavLink href="/" class={m ? 'active' : undefined} exact>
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
          {m ? (
            <>
              <span class="crumb-slash" aria-hidden="true">
                /
              </span>
              <ServerSwitcher id={m[1]} sub={m[2] || ''} />
            </>
          ) : null}
        </div>
        <button class="search-trigger" onClick={openPalette} aria-label="Search and jump to (Ctrl+K)">
          <Search aria-hidden="true" />
          <span class="search-trigger-text">Search or jump to…</span>
          <span class="search-trigger-keys" aria-hidden="true">
            <kbd class="kbd">{isMac ? '⌘' : 'Ctrl'}</kbd>
            <kbd class="kbd">K</kbd>
          </span>
        </button>
        <div class="topbar-right">
          <StatusCluster />
          <span class="topbar-sep" aria-hidden="true" />
          {assistantVisible() ? (
            <Button variant="ghost" icon class={cls('bar-btn', drawer.value && 'pressed')} aria-label="Assistant" title="Assistant" aria-expanded={drawer.value} onClick={() => toggleDrawer()}>
              <Sparkles />
            </Button>
          ) : null}
          <ActivityMenu />
          <ThemeToggle />
          {u ? <AccountMenu /> : null}
        </div>
      </header>
      <CommandPalette onSignOut={signOut} />
    </>
  );
}

export function Toasts() {
  return (
    <div class="toasts" aria-live="polite">
      {toasts.value.map((t) => (
        <div class={cls('toast', t.kind)} key={t.id} role={t.kind === 'danger' ? 'alert' : 'status'}>
          <span class="toast-icon" aria-hidden="true">
            {t.kind === 'danger' ? <CircleAlert /> : t.kind === 'ok' ? <Check /> : <Info />}
          </span>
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
                  <it.icon aria-hidden="true" /> <span class="truncate">{it.label}</span>
                </NavLink>
              ))}
            </div>
          );
        })}
      </nav>
    </aside>
  );
}

/** `<main>` of a shell: its content fades in softly whenever the path changes. */
export function ShellMain({ children, class: c }: { children: ComponentChildren; class?: string }) {
  const [loc] = useLocation();
  const ref = usePageMotion<HTMLElement>(loc);
  return (
    <main class={cls('content', c)} ref={ref}>
      {children}
    </main>
  );
}

/** Fades in when the top-level section (servers, account, admin, a server) changes. */
export function SectionFade({ children }: { children: ComponentChildren }) {
  const [loc] = useLocation();
  const parts = loc.split('/');
  const section = parts[1] === 'server' ? `server/${parts[2]}` : parts[1] || '';
  const ref = useEnterOn<HTMLDivElement>(section, true);
  return (
    <div class="section" ref={ref}>
      {children}
    </div>
  );
}

/** Plain wrapper that fades in on every path change (tab panels outside a shell). */
export function PathFade({ children }: { children: ComponentChildren }) {
  const [loc] = useLocation();
  const ref = usePageMotion<HTMLDivElement>(loc);
  return <div ref={ref}>{children}</div>;
}
