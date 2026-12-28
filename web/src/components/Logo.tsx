import { config } from '@/lib/store';
import { cls } from '@/lib/format';

// The Rexactyl mark: a faceted T-rex head mid-roar. Drawn on a 64 grid by hand.
// Colours come from --mark-* variables so it follows the theme; `mono` is a single-colour
// silhouette (eye and nostril cut out) that takes `currentColor`.
const OUTLINE =
  'M5.5 63C8 54 11 46 11.5 37C11.8 30 12.5 22.5 17.5 15L29.5 9.5L38.5 7.8L43.5 11L56 12.5L60 13.8L63.5 18L63 25L38.5 28.3L30.5 31L56 34.6L57 38.8L43.5 43.6L35 45.4C30 47.6 26.8 51.5 25.2 56L23 63Z';
const MOUTH = 'M62.6 25.05L38.5 28.3L30.5 31L56 34.6Q56.6 30.2 62.6 25.05Z';
const HI = 'M17.5 15L29.5 9.5L38.5 7.8L43.5 11L56 12.5L60 13.8L63.5 18L47 17.6L37 14.6L24.5 19.5Z';
const MID = 'M11.5 37C11.8 30 12.5 22.5 17.5 15L24.5 19.5L20 31Z';
const SH = 'M30.5 31L56 34.6L57 38.8L43.5 43.6L35 45.4C30 47.6 26.8 51.5 25.2 56L23 63L15 63L18.5 48L23.5 38Z';
const TEETH =
  'M57.05 25.61L58.5 28.71L59.95 25.61ZM51.1 26.41L52.5 29.41L53.9 26.41ZM45.3 27.22L46.5 29.82L47.7 27.22ZM50.15 33.96L51.5 31.06L52.85 33.96ZM43.3 32.98L44.5 30.48L45.7 32.98Z';
const EYE = 'M37.2 14.6L45 16.2L40.2 19.2ZM58.6 16L61.3 16.6L59.8 18Z';
export const MARK_VIEWBOX = '2.5 4.5 63 63';

export function Mark({ size = 28, mono, class: c, title }: { size?: number; mono?: boolean; class?: string; title?: string }) {
  return (
    <svg class={cls('mark', c)} width={size} height={size} viewBox={MARK_VIEWBOX} role={title ? 'img' : undefined} aria-hidden={title ? undefined : true} aria-label={title}>
      {mono ? (
        <path fill="currentColor" fill-rule="evenodd" d={OUTLINE + EYE} />
      ) : (
        <>
          <path fill="var(--mark-mouth)" d={MOUTH} />
          <path fill="var(--mark)" d={OUTLINE} />
          <path fill="var(--mark-mid)" d={MID} />
          <path fill="var(--mark-hi)" d={HI} />
          <path fill="var(--mark-sh)" d={SH} />
          <path fill="var(--mark-teeth)" d={TEETH} />
          <path fill="var(--mark-eye)" d={EYE} />
        </>
      )}
    </svg>
  );
}

export function Wordmark({ class: c }: { class?: string }) {
  return <span class={cls('wordmark', c)}>{config.value.name || 'Rexactyl'}</span>;
}
