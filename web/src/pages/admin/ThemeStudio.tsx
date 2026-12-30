import { ComponentChildren } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { useLocation } from 'wouter-preact';
import { Bell, Code2, Compass, Download, ImagePlus, LogIn, Palette, RotateCcw, Server, Shapes, Sparkles, Square, Tag, Terminal, Trash2, Upload, Wallpaper } from 'lucide-preact';
import { themeApi } from '@/api/admin';
import { applyLook, DEFAULT_LOOK, hueColor, isDefault, Look, look, normalizeLook, publishLook, safeImage, savedLook } from '@/lib/look';
import { ICON_PACKS, IconPack, loadIcons } from '@/lib/icons';
import { config, forceMode, theme, toggleTheme } from '@/lib/store';
import { useAction, useTitle } from '@/lib/hooks';
import { cls } from '@/lib/format';
import { toast } from '@/lib/toast';
import { Badge, Button, Checkbox, ConfirmModal, Input, Meter, PageHead, Panel, Select, Switch, Textarea } from '@/components/ui';
import { ColorField, Slider } from '@/components/ColorField';
import { Mark, Wordmark } from '@/components/Logo';
import { ServersPreview } from '@/components/servers/Preview';
import { LazyCodeEditor } from '@/components/LazyCodeEditor';
import { ACCENTS, PRESETS } from './theme-presets';

type Set = (patch: Partial<Look>) => void;
type Section = { id: string; label: string; icon: any; body: (l: Look, set: Set) => ComponentChildren };

/** What a preset leaves alone: the server list, names, texts, images and custom CSS are the admin's own. */
const OWN: (keyof Look)[] = ['servers', 'serverStats', 'logo', 'logoSize', 'hideName', 'icon', 'login', 'loginTitle', 'loginText', 'footer', 'notice', 'noticeKind', 'noticeLink', 'css', 'image'];
const usePreset = (cur: Look, p: Partial<Look>): Partial<Look> => ({ ...DEFAULT_LOOK, ...Object.fromEntries(OWN.map((k) => [k, cur[k]])), ...p });

export default function ThemeStudio() {
  useTitle('Theme studio');
  const [, navigate] = useLocation();
  const l = look.value;
  const saved = savedLook.value;
  const dirty = JSON.stringify(l) !== JSON.stringify(saved);
  const [tab, setTab] = useState('presets');
  const [reset, setReset] = useState(false);
  const file = useRef<HTMLInputElement>(null);
  const set: Set = (patch) => {
    const next = normalizeLook({ ...look.peek(), ...patch });
    applyLook(next);
    if (patch.mode) forceMode(next.mode);
  };

  // The draft lives only while this page is open.
  useEffect(
    () => () => {
      applyLook(savedLook.peek());
      forceMode(savedLook.peek().mode);
    },
    []
  );

  const publish = useAction(async () => {
    const draft = look.peek();
    publishLook(await themeApi.save(isDefault(draft) ? null : draft));
    toast('Theme published. Everyone sees it on their next page load.');
  });
  useEffect(() => {
    if (publish.error) toast.error(publish.error);
  }, [publish.error]);

  const exportFile = () => {
    const url = URL.createObjectURL(new Blob([JSON.stringify({ ribbon_theme: 1, look: l }, null, 2)], { type: 'application/json' }));
    const a = Object.assign(document.createElement('a'), { href: url, download: 'ribbon-theme.json' });
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  };
  const importFile = async (f: File) => {
    try {
      const j = JSON.parse(await f.text());
      if (!j?.look || typeof j.look !== 'object') throw new Error();
      set(normalizeLook(j.look));
      toast('Theme loaded. Publish it to use it.');
    } catch {
      toast('This is not a Ribbon theme file.', 'danger');
    }
  };

  const section = SECTIONS.find((s) => s.id === tab)!;
  return (
    <div>
      <PageHead
        title="Theme studio"
        sub="Changes show right here on the whole panel. Nobody else sees them until you publish."
        actions={
          <>
            <input
              ref={file}
              type="file"
              accept="application/json,.json"
              hidden
              onChange={(e) => {
                const t = e.target as HTMLInputElement;
                if (t.files?.[0]) importFile(t.files[0]);
                t.value = '';
              }}
            />
            <Button onClick={() => file.current?.click()}>
              <Upload /> Import
            </Button>
            <Button onClick={exportFile}>
              <Download /> Export
            </Button>
            <Button icon aria-label="Back to the default look" title="Back to the default look" disabled={isDefault(l)} onClick={() => setReset(true)}>
              <RotateCcw />
            </Button>
          </>
        }
      />
      <div class={cls('studio', tab === 'servers' && 'wide')}>
        <nav class="studio-tabs" aria-label="Theme settings">
          {SECTIONS.map((s) => (
            <button type="button" key={s.id} class={cls(s.id === tab && 'active')} aria-current={s.id === tab} onClick={() => setTab(s.id)}>
              <s.icon aria-hidden="true" /> {s.label}
            </button>
          ))}
        </nav>
        <Panel title={section.label} class="studio-panel">
          <div class="studio-fields" key={tab}>
            {section.body(l, set)}
          </div>
        </Panel>
        <div class="studio-preview">{tab === 'login' ? <LoginPreview l={l} /> : tab === 'servers' ? <ServersPreview view={l.servers} stats={l.serverStats} /> : <Preview />}</div>
      </div>
      {dirty ? (
        <div class="studio-bar" role="status">
          <span>You have unpublished changes.</span>
          <Button size="sm" variant="ghost" onClick={() => (applyLook(saved), forceMode(saved.mode))} disabled={publish.busy}>
            Discard
          </Button>
          <Button size="sm" variant="primary" loading={publish.busy} onClick={publish.run}>
            Publish
          </Button>
        </div>
      ) : null}
      <ConfirmModal open={reset} onClose={() => setReset(false)} title="Back to the default look" confirmLabel="Reset" danger={false} onConfirm={() => (set(DEFAULT_LOOK), navigate('/admin/theme'))}>
        Every setting here goes back to how Ribbon ships, your logo and texts included. It only counts once you publish.
      </ConfirmModal>
    </div>
  );
}

// ---------- controls ----------
function Cards<T extends string>({ label, value, onValue, options, kind }: { label: string; value: T; onValue: (v: T) => void; options: { value: T; label: string }[]; kind: string }) {
  return (
    <div class="field">
      <span class="label">{label}</span>
      <div class="pick-cards" role="radiogroup" aria-label={label}>
        {options.map((o) => (
          <button type="button" role="radio" aria-checked={o.value === value} key={o.value} onClick={() => onValue(o.value)}>
            <span class={`thumb thumb-${kind} is-${o.value}`} aria-hidden="true">
              <i />
              <i />
              <i />
            </span>
            {o.label}
          </button>
        ))}
      </div>
    </div>
  );
}

const PACK_NAMES: Record<IconPack, string> = { lucide: 'Lucide', hugeicons: 'Hugeicons', pixel: 'Pixel', duotone: 'Duotone', solid: 'Solid', thin: 'Thin' };
const SAMPLES = ['server', 'folder', 'settings', 'users', 'database', 'rocket', 'shield', 'bell'];
// Lucide's own drawings of the samples, since its icons become whatever set is active.
const LUCIDE_SAMPLES: Record<string, string> = {
  server: '<rect width="20" height="8" x="2" y="2" rx="2"/><rect width="20" height="8" x="2" y="14" rx="2"/><path d="M6 6h.01M6 18h.01"/>',
  folder: '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>',
  settings: '<path d="M20 7h-9M14 17H5"/><circle cx="17" cy="17" r="3"/><circle cx="7" cy="7" r="3"/>',
  users: '<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M22 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75"/><circle cx="9" cy="7" r="4"/>',
  database: '<ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5v14a9 3 0 0 0 18 0V5M3 12a9 3 0 0 0 18 0"/>',
  rocket: '<path d="M4.5 16.5c-1.5 1.26-2 5-2 5s3.74-.5 5-2c.71-.84.7-2.13-.09-2.91a2.18 2.18 0 0 0-2.91-.09zM12 15l-3-3a22 22 0 0 1 2-3.95A12.88 12.88 0 0 1 22 2c0 2.72-.78 7.5-6 11a22.35 22.35 0 0 1-4 2z"/><path d="M9 12H4s.55-3.03 2-4c1.62-1.08 5 0 5 0M12 15v5s3.03-.55 4-2c1.08-1.62 0-5 0-5"/>',
  shield: '<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>',
  bell: '<path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9M10.3 21a1.94 1.94 0 0 0 3.4 0"/>',
};

function IconPacks({ value, onValue }: { value: IconPack; onValue: (v: IconPack) => void }) {
  const [sets, setSets] = useState<Partial<Record<IconPack, Record<string, [string, string]>>>>({});
  useEffect(() => {
    ICON_PACKS.forEach((p) => loadIcons(p).then((icons) => icons && setSets((s) => ({ ...s, [p]: icons })), () => {}));
  }, []);
  return (
    <div class="field">
      <span class="label">Icon set</span>
      <div class="pick-cards icon-packs" role="radiogroup" aria-label="Icon set">
        {ICON_PACKS.map((p) => (
          <button type="button" role="radio" aria-checked={p === value} key={p} onClick={() => onValue(p)}>
            <span class={cls('icon-samples', (p === 'lucide' || p === 'hugeicons') && 'lines')} aria-hidden="true">
              {SAMPLES.map((n) => {
                const [box, svg] = p === 'lucide' ? ['0 0 24 24', LUCIDE_SAMPLES[n]] : sets[p]?.[n] ?? ['0 0 24 24', ''];
                return <svg key={n} viewBox={box} stroke-width={p === 'lucide' ? 2 : 1.5} dangerouslySetInnerHTML={{ __html: svg }} />;
              })}
            </span>
            {PACK_NAMES[p]}
          </button>
        ))}
      </div>
      <div class="help">Used everywhere in the panel. A set is only downloaded when it is picked.</div>
    </div>
  );
}

function Segments<T extends string>({ label, value, onValue, options }: { label: string; value: T; onValue: (v: T) => void; options: [T, string][] }) {
  return (
    <div class="field">
      <span class="label">{label}</span>
      <div class="segments" role="radiogroup" aria-label={label}>
        {options.map(([v, text]) => (
          <button type="button" role="radio" aria-checked={v === value} key={v} onClick={() => onValue(v)}>
            {text}
          </button>
        ))}
      </div>
    </div>
  );
}

function ImageField({ label, value, onValue, help }: { label: string; value: string; onValue: (url: string) => void; help?: string }) {
  const [text, setText] = useState(value);
  const input = useRef<HTMLInputElement>(null);
  const up = useAction(async (f: File) => onValue(await themeApi.upload(f)));
  useEffect(() => setText(value), [value]);
  useEffect(() => {
    if (up.error) toast.error(up.error);
  }, [up.error]);
  const take = (f?: File | null) => {
    if (!f) return;
    if (f.size > 8 * 1024 * 1024) return toast('Images can be up to 8 MiB.', 'danger');
    up.run(f);
  };
  return (
    <div class="field" onDragOver={(e) => e.preventDefault()} onDrop={(e) => (e.preventDefault(), take(e.dataTransfer?.files[0]))}>
      <span class="label">{label}</span>
      <div class="image-field">
        <button type="button" class="image-thumb" onClick={() => input.current?.click()} aria-label={`Upload: ${label}`} style={value ? { backgroundImage: `url("${value}")` } : undefined}>
          {up.busy ? <span class="spin" /> : value ? null : <ImagePlus />}
        </button>
        <div class="grow stack-sm">
          <input
            class="input"
            value={text}
            placeholder="https://… or upload"
            aria-label={`${label}: link`}
            onInput={(e) => setText((e.target as HTMLInputElement).value)}
            onChange={() => {
              const url = safeImage(text);
              if (text && !url) toast('Use a full https:// link to an image.', 'danger');
              onValue(url);
            }}
          />
          <div class="row">
            <Button size="sm" loading={up.busy} onClick={() => input.current?.click()}>
              <Upload /> Upload
            </Button>
            {value ? (
              <Button size="sm" variant="ghost" onClick={() => onValue('')}>
                <Trash2 /> Remove
              </Button>
            ) : null}
          </div>
        </div>
      </div>
      {help ? <div class="help">{help}</div> : null}
      <input
        ref={input}
        type="file"
        accept="image/png,image/jpeg,image/webp,image/avif,image/gif,image/svg+xml"
        hidden
        onChange={(e) => {
          const t = e.target as HTMLInputElement;
          take(t.files?.[0]);
          t.value = '';
        }}
      />
    </div>
  );
}

// ---------- sections ----------
const SECTIONS: Section[] = [
  {
    id: 'presets',
    label: 'Presets',
    icon: Sparkles,
    body: (l, set) => (
      <>
        <div class="presets">
          {PRESETS.map((p) => (
            <button type="button" key={p.name} onClick={() => set(usePreset(l, p.look))}>
              <span class="preset-art" style={{ '--p-bg': p.swatch[0], '--p-panel': p.swatch[1], '--p-accent': p.swatch[2] } as any} aria-hidden="true">
                <i />
                <i />
                <i />
              </span>
              {p.name}
            </button>
          ))}
        </div>
        <p class="faint small">A preset is a starting point: change anything after picking one. Your server list, logo, texts and custom CSS stay.</p>
        <Button onClick={() => set(shuffle(l))}>
          <Sparkles /> Surprise me
        </Button>
      </>
    ),
  },
  {
    id: 'colors',
    label: 'Colors',
    icon: Palette,
    body: (l, set) => (
      <>
        <ColorField label="Accent" value={l.accent ?? '#f08a3e'} onValue={(accent) => set({ accent })} swatches={ACCENTS} />
        <div class="color-swatches">
          {ACCENTS.map((a) => (
            <button type="button" key={a} class={cls('color-swatch', (l.accent ?? '#f08a3e') === a && 'on')} style={{ background: a }} aria-label={`Accent ${a}`} onClick={() => set({ accent: a === '#f08a3e' ? null : a })} />
          ))}
        </div>
        <Slider label="Tint of the greys" value={l.tint} min={0} max={100} unit="%" onValue={(tint) => set({ tint })} />
        <Slider label="Tint color" class="hue-range" value={l.hue} min={0} max={360} unit="°" disabled={!l.tint} onValue={(hue) => set({ hue })} />
        <Slider label="Dark theme: black to grey" value={l.depth} min={-100} max={100} onValue={(depth) => set({ depth })} />
        <Segments label="Light and dark" value={l.mode} onValue={(mode) => set({ mode })} options={[['any', 'User picks'], ['system', 'Automatic'], ['dark', 'Dark'], ['light', 'Light']]} />
        {l.mode === 'any' ? (
          <Button size="sm" onClick={toggleTheme}>
            Look at the {theme.value === 'dark' ? 'light' : 'dark'} theme
          </Button>
        ) : null}
      </>
    ),
  },
  {
    id: 'navigation',
    label: 'Navigation',
    icon: Compass,
    body: (l, set) => (
      <>
        <Cards label="Top bar" kind="nav" value={l.nav} onValue={(nav) => set({ nav })} options={[{ value: 'bar', label: 'Bar' }, { value: 'floating', label: 'Floating' }, { value: 'islands', label: 'Islands' }, { value: 'centered', label: 'Centered' }, { value: 'rail', label: 'Side rail' }]} />
        {l.nav !== 'rail' ? <Slider label="Bar height" value={l.navHeight} min={48} max={76} unit="px" onValue={(navHeight) => set({ navHeight })} /> : null}
        <Switch checked={l.navGlass} onChange={(navGlass) => set({ navGlass })} label="Frosted glass" />
        <Cards label="Side menu" kind="side" value={l.side} onValue={(side) => set({ side })} options={[{ value: 'solid', label: 'Solid' }, { value: 'plain', label: 'Plain' }, { value: 'card', label: 'Card' }]} />
        <Cards label="Active item" kind="active" value={l.active} onValue={(active) => set({ active })} options={[{ value: 'bar', label: 'Marker' }, { value: 'soft', label: 'Soft' }, { value: 'fill', label: 'Filled' }, { value: 'line', label: 'Line' }]} />
        <Slider label="Side menu width" value={l.sideWidth} min={200} max={320} step={4} unit="px" onValue={(sideWidth) => set({ sideWidth })} />
        <Switch checked={l.sideRight} onChange={(sideRight) => set({ sideRight })} label="Side menu on the right" />
        <p class="faint small">On phones the panel always uses the compact bar.</p>
      </>
    ),
  },
  {
    id: 'servers',
    label: 'Server list',
    icon: Server,
    body: (l, set) => (
      <>
        <Cards label="Look" kind="servers" value={l.servers} onValue={(servers) => set({ servers })} options={[{ value: 'cards', label: 'Wide cards' }, { value: 'rows', label: 'Full rows' }, { value: 'details', label: 'List with details' }, { value: 'compact', label: 'Compact' }]} />
        <Switch checked={l.serverStats} onChange={(serverStats) => set({ serverStats })} label="Stats bar above the list" />
        <p class="faint small">Everyone sees their servers this way. Sorting, order and groups stay each person's own.</p>
      </>
    ),
  },
  {
    id: 'background',
    label: 'Background',
    icon: Wallpaper,
    body: (l, set) => (
      <>
        <Cards label="Background" kind="fill" value={l.fill} onValue={(fill) => set({ fill })} options={[{ value: 'none', label: 'Plain' }, { value: 'gradient', label: 'Gradient' }, { value: 'glow', label: 'Glow' }, { value: 'image', label: 'Image' }]} />
        {l.fill === 'gradient' || l.fill === 'glow' ? (
          <>
            <div class="form-grid">
              <ColorField label="First color" value={l.c1} onValue={(c1) => set({ c1 })} swatches={ACCENTS} />
              <ColorField label="Second color" value={l.c2} onValue={(c2) => set({ c2 })} swatches={ACCENTS} />
            </div>
            <Slider label="Strength" value={l.strength} min={0} max={100} unit="%" onValue={(strength) => set({ strength })} />
            {l.fill === 'gradient' ? <Slider label="Angle" value={l.angle} min={0} max={360} unit="°" onValue={(angle) => set({ angle })} /> : null}
            <Switch checked={l.animate} onChange={(animate) => set({ animate })} label="Move slowly" />
          </>
        ) : null}
        {l.fill === 'image' ? (
          <>
            <ImageField label="Image" value={l.image} onValue={(image) => set({ image })} help="PNG, JPEG, WebP, AVIF, GIF or SVG, up to 8 MiB." />
            <Slider label="Dim" value={l.imageDim} min={0} max={95} unit="%" onValue={(imageDim) => set({ imageDim })} />
            <Slider label="Blur" value={l.imageBlur} min={0} max={40} unit="px" onValue={(imageBlur) => set({ imageBlur })} />
          </>
        ) : null}
        <Cards label="Pattern" kind="pattern" value={l.pattern} onValue={(pattern) => set({ pattern })} options={[{ value: 'none', label: 'None' }, { value: 'dots', label: 'Dots' }, { value: 'grid', label: 'Grid' }, { value: 'lines', label: 'Lines' }, { value: 'cross', label: 'Crosses' }]} />
        {l.pattern !== 'none' ? (
          <>
            <Slider label="Pattern size" value={l.patternSize} min={10} max={60} unit="px" onValue={(patternSize) => set({ patternSize })} />
            <Slider label="Pattern strength" value={l.patternStrength} min={0} max={100} unit="%" onValue={(patternStrength) => set({ patternStrength })} />
          </>
        ) : null}
        <Slider label="Panel opacity" value={l.panels} min={40} max={100} unit="%" onValue={(panels) => set({ panels })} />
        <Checkbox checked={l.fillLoginOnly} onChange={(fillLoginOnly) => set({ fillLoginOnly })} label="Only on the sign-in page" desc="The rest of the panel keeps a plain background." />
      </>
    ),
  },
  {
    id: 'shape',
    label: 'Shape and text',
    icon: Square,
    body: (l, set) => (
      <>
        <Slider label="Corner radius" value={l.radius} min={0} max={20} unit="px" onValue={(radius) => set({ radius })} />
        <Segments label="Borders" value={l.border} onValue={(border) => set({ border })} options={[['none', 'None'], ['normal', 'Normal'], ['strong', 'Strong']]} />
        <Segments label="Shadows" value={l.shadow} onValue={(shadow) => set({ shadow })} options={[['none', 'None'], ['soft', 'Soft'], ['strong', 'Strong']]} />
        <Segments label="Main buttons" value={l.button} onValue={(button) => set({ button })} options={[['solid', 'Solid'], ['gradient', 'Gradient'], ['glow', 'Glow'], ['outline', 'Outline']]} />
        <Segments label="Spacing" value={l.density} onValue={(density) => set({ density })} options={[['compact', 'Compact'], ['normal', 'Normal'], ['roomy', 'Roomy']]} />
        <Select label="Font" value={l.font} onValue={(font) => set({ font: font as Look['font'] })} options={[{ value: 'system', label: 'System' }, { value: 'rounded', label: 'Rounded' }, { value: 'humanist', label: 'Humanist' }, { value: 'serif', label: 'Serif' }, { value: 'mono', label: 'Monospace' }]} help="Uses fonts already on each device, so nothing is downloaded." />
        <Slider label="Text size" value={l.fontSize} min={13} max={18} step={0.5} unit="px" onValue={(fontSize) => set({ fontSize })} />
      </>
    ),
  },
  {
    id: 'icons',
    label: 'Icons',
    icon: Shapes,
    body: (l, set) => (
      <>
        <IconPacks value={l.icons} onValue={(icons) => set({ icons, iconWidth: icons === 'hugeicons' ? 1.5 : 2 })} />
        {l.icons === 'lucide' || l.icons === 'hugeicons' ? <Slider label="Line width" value={l.iconWidth} min={1} max={2.75} step={0.25} unit="px" onValue={(iconWidth) => set({ iconWidth })} /> : null}
      </>
    ),
  },
  {
    id: 'console',
    label: 'Console',
    icon: Terminal,
    body: (l, set) => (
      <>
        <Cards label="Colors" kind="term" value={l.term} onValue={(term) => set({ term })} options={[{ value: 'theme', label: 'Like the theme' }, { value: 'black', label: 'Black' }, { value: 'matrix', label: 'Green' }, { value: 'amber', label: 'Amber' }, { value: 'dracula', label: 'Dracula' }, { value: 'nord', label: 'Nord' }]} />
        <Slider label="Text size" value={l.termSize} min={10} max={20} step={0.5} unit="px" onValue={(termSize) => set({ termSize })} />
      </>
    ),
  },
  {
    id: 'brand',
    label: 'Branding',
    icon: Tag,
    body: (l, set) => (
      <>
        <ImageField label="Logo" value={l.logo} onValue={(logo) => set({ logo })} help="Replaces the Ribbon mark in the bar and on the sign-in page. SVG or a transparent PNG works best." />
        {l.logo ? (
          <>
            <Slider label="Logo height" value={l.logoSize} min={18} max={56} unit="px" onValue={(logoSize) => set({ logoSize })} />
            <Switch checked={l.hideName} onChange={(hideName) => set({ hideName })} label="Hide the panel name next to it" />
          </>
        ) : null}
        <ImageField label="Browser tab icon" value={l.icon} onValue={(icon) => set({ icon })} />
        <p class="faint small">The panel's name is in Admin &gt; Settings.</p>
      </>
    ),
  },
  {
    id: 'login',
    label: 'Sign-in page',
    icon: LogIn,
    body: (l, set) => (
      <>
        <Segments label="Position" value={l.login} onValue={(login) => set({ login })} options={[['left', 'Left'], ['center', 'Center'], ['right', 'Right']]} />
        <Input label="Heading" value={l.loginTitle} onValue={(loginTitle) => set({ loginTitle })} maxLength={80} placeholder="Welcome back" />
        <Textarea label="Text" value={l.loginText} onValue={(loginText) => set({ loginText })} maxLength={400} rows={3} />
        <Input label="Footer" value={l.footer} onValue={(footer) => set({ footer })} maxLength={160} placeholder={`${config.value.name} · v${config.value.version}`} help="Replaces the panel name and version under the form." />
      </>
    ),
  },
  {
    id: 'notice',
    label: 'Announcement',
    icon: Bell,
    body: (l, set) => (
      <>
        <Textarea label="Message" value={l.notice} onValue={(notice) => set({ notice: notice.replace(/\n/g, ' ') })} maxLength={240} rows={2} placeholder="Maintenance on Sunday, 02:00 to 04:00." help="A strip on top of every page. People can close it; a new message shows again." />
        <Segments label="Kind" value={l.noticeKind} onValue={(noticeKind) => set({ noticeKind })} options={[['info', 'Info'], ['ok', 'Good news'], ['warn', 'Warning'], ['danger', 'Urgent']]} />
        <LinkInput value={l.noticeLink} onValue={(noticeLink) => set({ noticeLink })} />
      </>
    ),
  },
  {
    id: 'css',
    label: 'Custom CSS',
    icon: Code2,
    body: (l, set) => (
      <>
        <div class="code-box tall">
          <LazyCodeEditor value={l.css} language="css" onChange={(css) => set({ css })} />
        </div>
        <p class="faint small">
          Added after everything else. Colors and sizes are variables such as <code>--accent</code>, <code>--surface</code> and <code>--r</code>. It runs for every user, so only paste CSS you trust.
        </p>
      </>
    ),
  },
];

function LinkInput({ value, onValue }: { value: string; onValue: (v: string) => void }) {
  const [text, setText] = useState(value);
  useEffect(() => setText(value), [value]);
  return <Input label="Link" value={text} onValue={setText} onBlur={() => onValue(text)} placeholder="https://status.example.com" help="Optional." />;
}

function shuffle(cur: Look): Partial<Look> {
  const one = <T,>(a: readonly T[]) => a[Math.floor(Math.random() * a.length)];
  const hue = Math.floor(Math.random() * 360);
  const fill = one(['none', 'glow', 'glow', 'gradient'] as const);
  return usePreset(cur, {
    accent: hueColor(hue, 0.74, 0.15),
    hue: (hue + one([0, 0, 180, 30])) % 360,
    tint: one([0, 30, 50, 80]),
    depth: one([-60, 0, 0, 25]),
    nav: one(['bar', 'floating', 'islands', 'centered', 'rail'] as const),
    side: one(['solid', 'plain', 'card'] as const),
    active: one(['bar', 'soft', 'fill', 'line'] as const),
    fill,
    c1: hueColor(hue, 0.6, 0.17),
    c2: hueColor((hue + one([40, 90, 200])) % 360, 0.55, 0.17),
    strength: one([18, 26, 34]),
    panels: fill === 'none' ? 100 : one([80, 90, 100]),
    pattern: one(['none', 'none', 'dots', 'grid'] as const),
    patternStrength: 30,
    radius: one([2, 6, 8, 12, 16]),
    button: one(['solid', 'gradient', 'glow'] as const),
  });
}

// ---------- preview ----------
function Preview() {
  const [on, setOn] = useState(true);
  return (
    <div class="stack">
      <Panel title="Survival" sub="play.example.com:25565" actions={<Badge kind="ok" dot>Running</Badge>}>
        <div class="stack-sm">
          <div class="spread small">
            <span class="muted">Memory</span>
            <span class="tabular">2.6 GiB / 4 GiB</span>
          </div>
          <Meter value={65} max={100} />
          <div class="spread small">
            <span class="muted">CPU</span>
            <span class="tabular">164% / 200%</span>
          </div>
          <Meter value={82} max={100} />
        </div>
      </Panel>
      <div class="panel term-panel studio-term" aria-hidden="true">
        <pre>
          {'[12:04:11 INFO]: Starting minecraft server\n[12:04:19 INFO]: Done (8.2s)! For help, type "help"\n'}
          <b>&gt; say hello</b>
        </pre>
      </div>
      <Panel title="Controls">
        <div class="stack">
          <div class="row-wrap">
            <Button variant="primary">Primary</Button>
            <Button>Default</Button>
            <Button variant="danger">Delete</Button>
          </div>
          <Input label="Text field" value="" placeholder="Nightly restart" />
          <div class="row-wrap" style={{ gap: 18 }}>
            <Switch checked={on} onChange={setOn} label="Switch" />
            <Checkbox checked={on} onChange={setOn} label="Checkbox" />
          </div>
          <div class="row-wrap">
            <Badge kind="accent">New</Badge>
            <Badge kind="ok">Online</Badge>
            <Badge kind="warn">Starting</Badge>
            <Badge kind="danger">Offline</Badge>
          </div>
        </div>
      </Panel>
    </div>
  );
}

function LoginPreview({ l }: { l: Look }) {
  return (
    <div class={`login-preview at-${l.login}`} aria-label="Sign-in page preview">
      <div class="login-preview-card">
        <div class="login-preview-brand">
          <Mark size={54} />
          <Wordmark />
        </div>
        {l.loginTitle ? <h3>{l.loginTitle}</h3> : null}
        {l.loginText ? <p>{l.loginText}</p> : null}
        <div class="login-preview-form">
          <i />
          <i />
          <b />
        </div>
        <small>{l.footer || `${config.value.name} · v${config.value.version}`}</small>
      </div>
    </div>
  );
}
