import { options } from 'preact';
import { signal } from '@preact/signals';

// Other icon sets for the Lucide icons used everywhere (Admin > Theme studio).
// Components keep importing from lucide-preact: every icon it draws passes
// through the hook below, which swaps the drawing when a set is active. An icon
// a set doesn't have stays as Lucide drew it. The sets are made by
// dev/build-icons.mjs and only downloaded when one is picked.

export const ICON_PACKS = ['lucide', 'hugeicons', 'pixel', 'duotone', 'solid', 'thin'] as const;
export type IconPack = (typeof ICON_PACKS)[number];
type Icons = Record<string, [viewBox: string, svg: string]>;

const LOAD: Record<Exclude<IconPack, 'lucide'>, () => Promise<{ default: unknown }>> = {
  hugeicons: () => import('@/icons/hugeicons.json'),
  pixel: () => import('@/icons/pixel.json'),
  duotone: () => import('@/icons/duotone.json'),
  solid: () => import('@/icons/solid.json'),
  thin: () => import('@/icons/thin.json'),
};
const loaded = new Map<IconPack, Icons>();

const active = signal<{ pack: IconPack; icons: Icons } | null>(null);
let wanted: IconPack = 'lucide';

export async function loadIcons(pack: IconPack): Promise<Icons | null> {
  if (pack === 'lucide') return null;
  let icons = loaded.get(pack);
  if (!icons) {
    icons = (await LOAD[pack]()).default as Icons;
    loaded.set(pack, icons);
  }
  return icons;
}

/** Switch every icon on screen; resolves once the set is there. */
export async function useIconPack(pack: IconPack) {
  wanted = pack;
  if (pack === 'lucide') return void (active.value = null);
  if (active.peek()?.pack === pack) return;
  try {
    const icons = (await loadIcons(pack))!;
    if (wanted === pack) active.value = { pack, icons };
  } catch {
    /* offline or an old page after an update: keep the current icons */
  }
}

const NAME = /(?:^|\s)lucide-([a-z0-9-]+)/g;

const prev = options.vnode;
options.vnode = (vnode) => {
  const props = vnode.props as any;
  if (vnode.type === 'svg' && typeof props?.class === 'string' && props.class.includes('lucide-')) {
    // Read while the icon renders, so the icon follows the signal by itself.
    const set = active.value;
    if (set) {
      for (const m of props.class.matchAll(NAME)) {
        const icon = set.icons[m[1]];
        if (!icon) continue;
        const line = set.pack === 'hugeicons';
        Object.assign(props, { viewBox: icon[0], children: undefined, dangerouslySetInnerHTML: { __html: icon[1] }, 'stroke-width': line ? 1.5 : 0, stroke: line ? 'currentColor' : 'none', fill: line ? 'none' : 'currentColor' });
        break;
      }
    }
    // A new element per set: an <svg> filled by innerHTML can't go back to children.
    vnode.key ??= set?.pack ?? 'lucide';
  }
  prev?.(vnode);
};
