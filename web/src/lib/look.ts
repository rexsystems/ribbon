import { signal } from '@preact/signals';
import { ICON_PACKS, IconPack, useIconPack } from './icons';

// The panel's look, made in Admin > Theme studio. It arrives with the public
// config as one JSON document; `normalizeLook` checks every value (it ends up
// in CSS), `lookCss` turns it into variables on top of base.css and look.css
// does the rest through data attributes on <html>. Anything left at its
// default emits nothing, so an untouched panel is exactly the stock design.

export type Mode = 'dark' | 'light';
export const NAVS = ['bar', 'floating', 'islands', 'centered', 'rail'] as const;
export const SIDES = ['solid', 'plain', 'card'] as const;
export const ACTIVES = ['bar', 'soft', 'fill', 'line'] as const;
export const FILLS = ['none', 'gradient', 'glow', 'image'] as const;
export const PATTERNS = ['none', 'dots', 'grid', 'lines', 'cross'] as const;
export const SHADOWS = ['none', 'soft', 'strong'] as const;
export const BORDERS = ['none', 'normal', 'strong'] as const;
export const DENSITIES = ['compact', 'normal', 'roomy'] as const;
export const BUTTONS = ['solid', 'gradient', 'glow', 'outline'] as const;
export const FONTS = ['system', 'rounded', 'humanist', 'serif', 'mono'] as const;
export const TERMS = ['theme', 'black', 'matrix', 'amber', 'dracula', 'nord'] as const;
export const SERVER_LISTS = ['cards', 'rows', 'details', 'compact'] as const;
export const LOGINS = ['center', 'left', 'right'] as const;
export const NOTICES = ['info', 'ok', 'warn', 'danger'] as const;
type Of<T extends readonly string[]> = T[number];

export interface Look {
  accent: string | null;
  /** Tints the greys: hue 0-360 and strength 0-100. Depth moves the dark theme from black (-100) to grey (100). */
  hue: number;
  tint: number;
  depth: number;
  mode: 'any' | 'system' | Mode;
  nav: Of<typeof NAVS>;
  navHeight: number;
  navGlass: boolean;
  side: Of<typeof SIDES>;
  sideRight: boolean;
  sideWidth: number;
  active: Of<typeof ACTIVES>;
  fill: Of<typeof FILLS>;
  c1: string;
  c2: string;
  angle: number;
  strength: number;
  animate: boolean;
  image: string;
  imageBlur: number;
  imageDim: number;
  pattern: Of<typeof PATTERNS>;
  patternSize: number;
  patternStrength: number;
  fillLoginOnly: boolean;
  /** Opacity of panels, 40-100. */
  panels: number;
  radius: number;
  border: Of<typeof BORDERS>;
  shadow: Of<typeof SHADOWS>;
  density: Of<typeof DENSITIES>;
  /** How everyone's server list looks. */
  servers: Of<typeof SERVER_LISTS>;
  /** The numbers above it: running, players, CPU, memory and what comes up. */
  serverStats: boolean;
  button: Of<typeof BUTTONS>;
  font: Of<typeof FONTS>;
  fontSize: number;
  icons: IconPack;
  /** Line width of the icon sets drawn with lines. */
  iconWidth: number;
  term: Of<typeof TERMS>;
  termSize: number;
  logo: string;
  logoSize: number;
  hideName: boolean;
  icon: string;
  login: Of<typeof LOGINS>;
  loginTitle: string;
  loginText: string;
  footer: string;
  notice: string;
  noticeKind: Of<typeof NOTICES>;
  noticeLink: string;
  css: string;
}

export const DEFAULT_LOOK: Look = {
  accent: null,
  hue: 260,
  tint: 0,
  depth: 0,
  mode: 'any',
  nav: 'bar',
  navHeight: 60,
  navGlass: false,
  side: 'solid',
  sideRight: false,
  sideWidth: 248,
  active: 'bar',
  fill: 'none',
  c1: '#f08a3e',
  c2: '#7c5cff',
  angle: 135,
  strength: 35,
  animate: false,
  image: '',
  imageBlur: 0,
  imageDim: 50,
  pattern: 'none',
  patternSize: 24,
  patternStrength: 40,
  fillLoginOnly: false,
  panels: 100,
  radius: 8,
  border: 'normal',
  shadow: 'soft',
  density: 'normal',
  servers: 'cards',
  serverStats: true,
  button: 'solid',
  font: 'system',
  fontSize: 15,
  icons: 'lucide',
  iconWidth: 2,
  term: 'theme',
  termSize: 13.5,
  logo: '',
  logoSize: 30,
  hideName: false,
  icon: '',
  login: 'center',
  loginTitle: '',
  loginText: '',
  footer: '',
  notice: '',
  noticeKind: 'info',
  noticeLink: '',
  css: '',
};

// ---------- checking ----------
const HEX = /^#[0-9a-f]{6}$/i;
export const isColor = (v: unknown): v is string => typeof v === 'string' && HEX.test(v);

/** An https link or an uploaded image; anything else is dropped. */
export function safeImage(v: unknown): string {
  if (typeof v !== 'string') return '';
  if (/^\/api\/ribbon\/theme\/[0-9a-f]{32}\.[a-z]{3,4}$/.test(v)) return v;
  return safeLink(v);
}
export function safeLink(v: unknown): string {
  if (typeof v !== 'string' || !v.trim()) return '';
  try {
    const u = new URL(v.trim());
    return u.protocol === 'https:' || u.protocol === 'http:' ? u.href : '';
  } catch {
    return '';
  }
}

const RANGES: Partial<Record<keyof Look, [number, number]>> = {
  hue: [0, 360],
  tint: [0, 100],
  depth: [-100, 100],
  navHeight: [48, 76],
  sideWidth: [200, 320],
  angle: [0, 360],
  strength: [0, 100],
  imageBlur: [0, 40],
  imageDim: [0, 95],
  patternSize: [10, 60],
  patternStrength: [0, 100],
  panels: [40, 100],
  radius: [0, 20],
  fontSize: [13, 18],
  iconWidth: [1, 2.75],
  termSize: [10, 20],
  logoSize: [18, 56],
};
const CHOICES: Partial<Record<keyof Look, readonly string[]>> = {
  mode: ['any', 'system', 'dark', 'light'],
  nav: NAVS,
  side: SIDES,
  active: ACTIVES,
  fill: FILLS,
  pattern: PATTERNS,
  border: BORDERS,
  shadow: SHADOWS,
  density: DENSITIES,
  servers: SERVER_LISTS,
  button: BUTTONS,
  font: FONTS,
  icons: ICON_PACKS,
  term: TERMS,
  login: LOGINS,
  noticeKind: NOTICES,
};

export function normalizeLook(raw: unknown): Look {
  const r = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
  const out: any = { ...DEFAULT_LOOK };
  for (const k of Object.keys(DEFAULT_LOOK) as (keyof Look)[]) {
    const v = r[k];
    if (v === undefined) continue;
    const range = RANGES[k];
    const choice = CHOICES[k];
    if (range) {
      if (typeof v === 'number' && isFinite(v)) out[k] = Math.min(range[1], Math.max(range[0], v));
    } else if (choice) {
      if (choice.includes(v as string)) out[k] = v;
    } else if (k === 'accent') out[k] = isColor(v) ? v.toLowerCase() : null;
    else if (k === 'c1' || k === 'c2') out[k] = isColor(v) ? v.toLowerCase() : DEFAULT_LOOK[k];
    else if (k === 'image' || k === 'logo' || k === 'icon') out[k] = safeImage(v);
    else if (k === 'noticeLink') out[k] = safeLink(v);
    else if (typeof v === typeof DEFAULT_LOOK[k]) out[k] = typeof v === 'string' ? v.slice(0, k === 'css' ? 40_000 : 600) : v;
  }
  return out;
}

export const isDefault = (l: Look) => (Object.keys(DEFAULT_LOOK) as (keyof Look)[]).every((k) => l[k] === DEFAULT_LOOK[k]);

// ---------- color ----------
type Lch = [number, number, number];
const toLinear = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
const fromLinear = (c: number) => (c <= 0.0031308 ? 12.92 * c : 1.055 * c ** (1 / 2.4) - 0.055);

export function rgbOf(hex: string): [number, number, number] {
  return [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)) as [number, number, number];
}
function toLch(hex: string): Lch {
  const [r, g, b] = rgbOf(hex).map((x) => toLinear(x / 255));
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  const A = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
  const B = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
  return [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, Math.hypot(A, B), (Math.atan2(B, A) * 180) / Math.PI];
}
/** OKLCH to hex; colors the screen can't show lose chroma, not lightness. */
function fromLch([L, C, H]: Lch): string {
  const h = (H * Math.PI) / 180;
  for (let c = C; ; c -= 0.004) {
    const cc = Math.max(0, c);
    const a = cc * Math.cos(h);
    const b = cc * Math.sin(h);
    const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
    const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
    const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
    const rgb = [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s];
    if (cc === 0 || rgb.every((x) => x >= -0.0005 && x <= 1.0005))
      return '#' + rgb.map((x) => Math.round(255 * fromLinear(Math.min(1, Math.max(0, x)))).toString(16).padStart(2, '0')).join('');
  }
}
export const hueColor = (hue: number, light = 0.7, chroma = 0.13) => fromLch([light, chroma, hue]);
const rgba = (hex: string, a: number) => `rgba(${rgbOf(hex).join(', ')}, ${a})`;
const luminance = (hex: string) => {
  const [r, g, b] = rgbOf(hex).map((x) => toLinear(x / 255));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
/** Black or white, whichever reads better on `hex`. */
export const textOn = (hex: string) => (luminance(hex) > 0.2 ? '#14110d' : '#ffffff');

// The greys of base.css, which tint and depth move around.
const GREYS: Record<Mode, Record<string, string>> = {
  dark: { bg: '#0b0c0f', chrome: '#0f1014', surface: '#131419', 'surface-2': '#1a1b21', 'surface-3': '#23252c', hover: '#1c1d23', 'input-bg': '#0e0f13', border: '#23252c', 'border-soft': '#1b1c22', 'border-strong': '#31333c', text: '#eeece8', 'text-2': '#a8a9ae', 'text-3': '#6f717a', 'term-bg': '#08090b' },
  light: { bg: '#f5f5f3', chrome: '#fbfbfa', surface: '#ffffff', 'surface-2': '#f4f4f2', 'surface-3': '#eaeae7', hover: '#f0f0ed', 'input-bg': '#ffffff', border: '#e3e3df', 'border-soft': '#ececea', 'border-strong': '#d0d0cb', text: '#16161a', 'text-2': '#55565c', 'text-3': '#8b8c92', 'term-bg': '#fbfbfa' },
};

function greys(look: Look, mode: Mode): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [name, hex] of Object.entries(GREYS[mode])) {
    let [L, C, H] = toLch(hex);
    const isText = name.startsWith('text');
    if (look.tint) {
      const amount = look.tint / 100;
      C = amount * (mode === 'dark' ? (isText ? 0.03 : 0.055) : isText ? 0.04 : 0.03) * (mode === 'light' && L > 0.995 ? 0 : 1);
      H = look.hue;
    }
    if (look.depth && mode === 'dark' && !isText) L = look.depth < 0 ? L * (1 + (look.depth / 100) * (name === 'bg' || name === 'term-bg' ? 1 : 0.42)) : L + (look.depth / 100) * 0.1;
    out[name] = fromLch([L, C, H]);
  }
  return out;
}

function accents(hex: string, mode: Mode): Record<string, string> {
  let [L, C, H] = toLch(hex);
  // Keep it readable as text on the page: not too dark on dark, not too pale on light.
  L = mode === 'dark' ? Math.max(L, 0.62) : Math.min(L, 0.58);
  const a = fromLch([L, C, H]);
  return {
    accent: a,
    'accent-strong': fromLch([L + (mode === 'dark' ? 0.07 : -0.07), C, H]),
    'accent-soft': rgba(a, mode === 'dark' ? 0.13 : 0.09),
    'accent-line': rgba(a, 0.45),
    'accent-text': textOn(a),
    'mark-tail': a,
    focus: `0 0 0 2px var(--bg), 0 0 0 4px ${rgba(a, 0.5)}`,
  };
}

const FONT_STACKS: Record<Look['font'], string> = {
  system: '',
  rounded: "ui-rounded, 'SF Pro Rounded', 'Hiragino Maru Gothic ProN', Quicksand, Comfortaa, Manjari, 'Arial Rounded MT Bold', Calibri, sans-serif",
  humanist: "Seravek, 'Gill Sans Nova', Ubuntu, Calibri, 'DejaVu Sans', source-sans-pro, sans-serif",
  serif: "ui-serif, 'New York', Charter, 'Bitstream Charter', 'Sitka Text', Cambria, Georgia, serif",
  mono: 'var(--mono)',
};

const TERM_COLORS: Record<Exclude<Look['term'], 'theme'>, [bg: string, fg: string]> = {
  black: ['#000000', '#e6e6e6'],
  matrix: ['#030a05', '#5fe08a'],
  amber: ['#0d0802', '#ffb648'],
  dracula: ['#282a36', '#f8f8f2'],
  nord: ['#2e3440', '#e5e9f0'],
};

const block = (sel: string, vars: Record<string, string>) => {
  const body = Object.entries(vars).map(([k, v]) => `--${k}:${v}`);
  return body.length ? `${sel}{${body.join(';')}}\n` : '';
};

/** Hugeicons are thinner than Lucide by default, so their width is always written out. */
const ownIconWidth = (l: Look) => l.icons === 'hugeicons' || l.iconWidth !== DEFAULT_LOOK.iconWidth;

export function lookCss(look: Look): string {
  const root: Record<string, string> = {};
  const both: Record<Mode, Record<string, string>> = { dark: {}, light: {} };
  for (const m of ['dark', 'light'] as const) {
    if (look.tint || (look.depth && m === 'dark')) Object.assign(both[m], greys(look, m));
    if (look.accent) Object.assign(both[m], accents(look.accent, m));
    if (look.border === 'none') Object.assign(both[m], { border: 'transparent' });
    if (look.border === 'strong') Object.assign(both[m], { border: 'var(--border-strong)' });
    if (look.shadow === 'none') Object.assign(both[m], { 'panel-shadow': 'none' });
    if (look.shadow === 'strong') Object.assign(both[m], { 'panel-shadow': m === 'dark' ? '0 14px 40px rgba(0, 0, 0, 0.55), 0 2px 8px rgba(0, 0, 0, 0.4)' : '0 14px 40px rgba(22, 22, 26, 0.13), 0 2px 8px rgba(22, 22, 26, 0.07)' });
  }
  if (look.radius !== DEFAULT_LOOK.radius) Object.assign(root, { r: `${look.radius}px`, 'r-sm': `${Math.round(look.radius * 0.62)}px`, 'r-lg': `${Math.round(look.radius * 1.5)}px` });
  if (look.navHeight !== DEFAULT_LOOK.navHeight) root.bar = `${look.navHeight}px`;
  if (look.sideWidth !== DEFAULT_LOOK.sideWidth) root.sidebar = `${look.sideWidth}px`;
  if (look.density !== 'normal') Object.assign(root, look.density === 'compact' ? { h: '33px', 'h-sm': '27px' } : { h: '43px', 'h-sm': '33px' });
  if (look.font !== 'system') root.font = FONT_STACKS[look.font];
  if (look.fontSize !== DEFAULT_LOOK.fontSize) {
    const d = look.fontSize - DEFAULT_LOOK.fontSize;
    Object.assign(root, { 'fs-xs': `${12.5 + d}px`, 'fs-sm': `${14 + d}px`, fs: `${15 + d}px`, 'fs-md': `${16.5 + d}px`, 'fs-lg': `${20 + d}px`, 'fs-xl': `${26 + d}px` });
  }
  if (ownIconWidth(look)) root['icon-width'] = String(look.iconWidth);
  if (look.termSize !== DEFAULT_LOOK.termSize) root['term-size'] = `${look.termSize}px`;
  if (look.panels < 100) root.glass = `${look.panels}%`;
  if (look.fill !== 'none') {
    const s = look.strength / 100;
    if (look.fill === 'gradient') root['bg-fill'] = `linear-gradient(${look.angle}deg, ${rgba(look.c1, s)}, ${rgba(look.c2, s)})`;
    if (look.fill === 'glow')
      root['bg-fill'] = `radial-gradient(50% 55% at 12% 8%, ${rgba(look.c1, s)}, transparent 70%), radial-gradient(48% 55% at 88% 18%, ${rgba(look.c2, s)}, transparent 70%), radial-gradient(60% 50% at 60% 105%, ${rgba(look.c1, s * 0.7)}, transparent 70%)`;
    if (look.fill === 'image' && look.image) {
      root['bg-fill'] = `linear-gradient(color-mix(in srgb, var(--bg) ${look.imageDim}%, transparent), color-mix(in srgb, var(--bg) ${look.imageDim}%, transparent)), url("${look.image.replace(/["\\\n]/g, encodeURIComponent)}") center / cover no-repeat`;
      root['bg-blur'] = `${look.imageBlur}px`;
    }
  }
  if (look.pattern !== 'none') {
    const line = `color-mix(in srgb, var(--text) ${(look.patternStrength * 0.22).toFixed(1)}%, transparent)`;
    root['bg-pattern'] = {
      dots: `radial-gradient(${line} 1.2px, transparent 1.6px)`,
      grid: `linear-gradient(${line} 1px, transparent 1px), linear-gradient(90deg, ${line} 1px, transparent 1px)`,
      lines: `repeating-linear-gradient(${look.angle}deg, ${line} 0 1px, transparent 1px ${look.patternSize}px)`,
      cross: line, // drawn by a mask in look.css
    }[look.pattern];
    root['bg-size'] = look.pattern === 'lines' ? 'auto' : `${look.patternSize}px ${look.patternSize}px`;
  }
  let css = block(':root', root) + block("[data-theme='dark']", both.dark) + block("[data-theme='light']", both.light);
  if (look.term !== 'theme') {
    const [bg, fg] = TERM_COLORS[look.term];
    // The command line under the console follows its colors in both themes.
    css += block('.term-panel.term-panel', { 'term-bg': bg, 'term-fg': fg, text: fg, 'text-3': rgba(fg, 0.5), border: rgba(fg, 0.16) });
  }
  // Last, so it wins; a stray </style> can't end the element since it is set as text.
  return css + look.css;
}

/** Attributes look.css styles by. Defaults are left out. */
export function lookData(look: Look): Record<string, string> {
  const d: Record<string, string> = {};
  const put = (name: string, on: unknown, v = String(on)) => on && (d[name] = v);
  put('nav', look.nav !== 'bar' && look.nav);
  put('navglass', look.navGlass, '1');
  put('side', look.side !== 'solid' && look.side);
  put('sideright', look.sideRight, '1');
  put('active', look.active !== 'bar' && look.active);
  const hasFill = look.fill !== 'none' && (look.fill !== 'image' || !!look.image);
  put('fill', hasFill && look.fill);
  put('pattern', look.pattern !== 'none' && look.pattern);
  put('bgwhere', (hasFill || look.pattern !== 'none') && (look.fillLoginOnly ? 'login' : 'all'));
  put('animate', look.animate && (look.fill === 'gradient' || look.fill === 'glow'), '1');
  put('glass', look.panels < 100, '1');
  put('icons', look.icons !== 'lucide' && look.icons);
  put('iconwidth', ownIconWidth(look), '1');
  put('density', look.density !== 'normal' && look.density);
  put('button', look.button !== 'solid' && look.button);
  put('login', look.login !== 'center' && look.login);
  return d;
}

// ---------- applying ----------
/** What is on screen: the published look, or the studio's draft while it is open. */
export const look = signal<Look>(DEFAULT_LOOK);
/** The published one. */
export const savedLook = signal<Look>(DEFAULT_LOOK);

const ATTRS = ['nav', 'navglass', 'side', 'sideright', 'active', 'fill', 'pattern', 'bgwhere', 'animate', 'glass', 'density', 'button', 'login', 'icons', 'iconwidth'];
const CACHE = 'rx-look';

export function applyLook(l: Look): Promise<void> {
  look.value = l;
  const css = lookCss(l);
  let el = document.getElementById(CACHE) as HTMLStyleElement | null;
  if (!el) {
    el = document.createElement('style');
    el.id = CACHE;
  }
  // After the bundled stylesheets, wherever theme.js put it.
  if (el !== document.head.lastElementChild) document.head.append(el);
  if (el.textContent !== css) el.textContent = css;
  const data = lookData(l);
  const root = document.documentElement;
  for (const a of ATTRS) {
    if (data[a]) root.dataset[a] = data[a];
    else delete root.dataset[a];
  }
  setIcon(l.icon);
  return useIconPack(l.icons);
}

function setIcon(url: string) {
  const link = document.querySelector<HTMLLinkElement>('link[rel="icon"]');
  const href = url || '/favicon.svg';
  if (!link || link.getAttribute('href') === href) return;
  link.removeAttribute('type');
  link.setAttribute('href', href);
}

/** Use the look the panel published and remember it, so theme.js can paint the next load with it. */
export function publishLook(raw: unknown): Promise<void> {
  const l = normalizeLook(raw);
  savedLook.value = l;
  const icons = applyLook(l);
  try {
    if (isDefault(l)) localStorage.removeItem(CACHE);
    else localStorage.setItem(CACHE, JSON.stringify({ css: lookCss(l), data: lookData(l), mode: l.mode }));
  } catch {
    /* private mode */
  }
  return icons;
}
