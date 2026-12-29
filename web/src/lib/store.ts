import { signal, effect } from '@preact/signals';
import { http } from './http';
import { publishLook, savedLook } from './look';

export interface SiteConfig {
  name: string;
  locale: string;
  version: string;
  recaptcha: { enabled: boolean; site_key: string };
  look?: unknown;
  /** who sees the assistant; missing while it is off */
  assistant?: 'everyone' | 'admins';
}

export interface User {
  id: number;
  admin: boolean;
  username: string;
  email: string;
  first_name: string;
  last_name: string;
  language: string;
  /** not part of Pterodactyl's account transformer; filled from the login response or the 2FA probe */
  use_totp?: boolean;
}

export const config = signal<SiteConfig>({ name: 'Ribbon', locale: 'en', version: '', recaptcha: { enabled: false, site_key: '' } });
export const user = signal<User | null>(null);
export const booted = signal(false);

export type Theme = 'dark' | 'light';
function initialTheme(): Theme {
  const d = document.documentElement.dataset.theme;
  return d === 'light' ? 'light' : 'dark';
}
export const theme = signal<Theme>(initialTheme());
effect(() => {
  document.documentElement.dataset.theme = theme.value;
});
export function toggleTheme() {
  theme.value = theme.value === 'dark' ? 'light' : 'dark';
  try {
    localStorage.setItem('rx-theme', theme.value);
  } catch {
    /* private mode */
  }
}
// Follow the system until the user picks a theme.
try {
  const mq = matchMedia('(prefers-color-scheme: light)');
  mq.addEventListener('change', (e) => {
    const mode = savedLook.peek().mode;
    if (mode === 'system' || (mode === 'any' && !localStorage.getItem('rx-theme'))) theme.value = e.matches ? 'light' : 'dark';
  });
} catch {
  /* old browsers */
}

/** A look can fix the panel to one theme; 'any' leaves the choice to each user. */
export function forceMode(mode: string) {
  let t: string | null = mode;
  try {
    if (mode === 'any') t = localStorage.getItem('rx-theme');
  } catch {
    /* private mode */
  }
  if (t !== 'dark' && t !== 'light') t = matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
  theme.value = t as Theme;
}

/** The panel version this page was loaded from; saving settings reads the config again, this stays. */
export let pageVersion = '';

export async function loadConfig() {
  try {
    const c = await http.get<Partial<SiteConfig>>('/api/ribbon/config');
    if (c && typeof c === 'object') {
      pageVersion ||= c.version || '';
      config.value = { ...config.value, assistant: undefined, ...c, recaptcha: { ...config.value.recaptcha, ...(c.recaptcha || {}) } };
      // The icon set too, but not at any price: a slow download shows Lucide first.
      const icons = publishLook(c.look);
      forceMode(savedLook.peek().mode);
      await Promise.race([icons, new Promise((r) => setTimeout(r, 1200))]);
    }
  } catch {
    /* backend without the Ribbon config route (e.g. stock Pterodactyl): keep defaults */
  }
  document.title = config.value.name;
}

export async function loadUser(): Promise<User | null> {
  try {
    const res = await http.get<{ attributes: User }>('/api/client/account');
    const prev = user.peek();
    user.value = { ...res.attributes, use_totp: res.attributes.use_totp ?? (res.attributes as any)['2fa'] ?? prev?.use_totp };
  } catch {
    user.value = null;
  }
  return user.value;
}

export function setUserFromLogin(u: any) {
  if (!u) return;
  const prev = user.peek();
  user.value = {
    id: u.id ?? prev?.id,
    admin: Boolean(u.root_admin ?? u.admin ?? prev?.admin),
    username: u.username ?? prev?.username,
    email: u.email ?? prev?.email,
    first_name: u.name_first ?? u.first_name ?? prev?.first_name ?? '',
    last_name: u.name_last ?? u.last_name ?? prev?.last_name ?? '',
    language: u.language ?? prev?.language ?? 'en',
    use_totp: u.use_totp ?? prev?.use_totp,
  };
}
