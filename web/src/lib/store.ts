import { signal, effect } from '@preact/signals';
import { http } from './http';

export interface SiteConfig {
  name: string;
  locale: string;
  version: string;
  recaptcha: { enabled: boolean; site_key: string };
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

export const config = signal<SiteConfig>({ name: 'Rexactyl', locale: 'en', version: '', recaptcha: { enabled: false, site_key: '' } });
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
    if (!localStorage.getItem('rx-theme')) theme.value = e.matches ? 'light' : 'dark';
  });
} catch {
  /* old browsers */
}

export async function loadConfig() {
  try {
    const c = await http.get<Partial<SiteConfig>>('/api/rexactyl/config');
    if (c && typeof c === 'object') config.value = { ...config.value, ...c, recaptcha: { ...config.value.recaptcha, ...(c.recaptcha || {}) } };
  } catch {
    /* backend without the Rexactyl config route (e.g. stock Pterodactyl): keep defaults */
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
