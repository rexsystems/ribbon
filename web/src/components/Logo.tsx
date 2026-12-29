import { config } from '@/lib/store';
import { cls } from '@/lib/format';
import { look } from '@/lib/look';

// The Ribbon mark: one ribbon band folded into an R, with swallowtail ends.
// Drawn on a 512 grid. Colours come from --mark-* variables so it follows the theme;
// `mono` draws every part in `currentColor`. `badge` adds the rounded tile used for app icons.
const STEM = 'M150 150V410L182 386L214 410V150Z';
const TOP_FOLD = 'M150 150L214 96V150Z';
const BOWL = 'M214 96H292A88 88 0 0 1 292 272H214V208H290A24 24 0 0 0 290 160H214Z';
const LOW_FOLD = 'M214 208V272H246Z';
const LEG = 'M238 268H310L401 384L356 381L343 424Z';
const PLACE = 'translate(256 256) scale(1.06) translate(-268 -260)';

export function Mark({ size = 28, mono, badge, class: c, title }: { size?: number; mono?: boolean; badge?: boolean; class?: string; title?: string }) {
  const l = look.value;
  if (l.logo && !mono && !badge) return <img class={cls('brand-img', c)} src={l.logo} alt={title || ''} style={{ height: size > 60 ? Math.min(size, l.logoSize * 3) : l.logoSize }} />;
  const band = mono ? 'currentColor' : 'var(--mark)';
  const fold = mono ? 'currentColor' : 'var(--mark-fold)';
  const tail = mono ? 'currentColor' : 'var(--mark-tail)';
  return (
    <svg class={cls('mark', c)} width={size} height={size} viewBox={badge ? '0 0 512 512' : '70 60 372 380'} role={title ? 'img' : undefined} aria-hidden={title ? undefined : true} aria-label={title}>
      {badge && <rect width="512" height="512" rx="112" fill="var(--mark-tile)" />}
      <g transform={PLACE}>
        <path fill={band} d={STEM} />
        <path fill={fold} d={TOP_FOLD} />
        <path fill={band} d={BOWL} />
        <path fill={fold} d={LOW_FOLD} />
        <path fill={tail} d={LEG} />
      </g>
    </svg>
  );
}

export function Wordmark({ class: c }: { class?: string }) {
  if (look.value.logo && look.value.hideName) return null;
  return <span class={cls('wordmark', c)}>{config.value.name || 'Ribbon'}</span>;
}
