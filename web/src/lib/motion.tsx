import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

// Tiny motion helpers. Everything here animates transform/opacity only, never blocks
// input and turns itself off when the user asks for reduced motion.
const mq = typeof matchMedia === 'function' ? matchMedia('(prefers-reduced-motion: reduce)') : null;
export const reducedMotion = () => !!mq?.matches;

export const EASE_OUT = 'cubic-bezier(0.22, 1, 0.36, 1)';

/** Soft fade (and optional rise) on an element. */
export function enter(el: Element | null | undefined, opts: { y?: number; duration?: number } = {}) {
  if (!el || reducedMotion() || typeof (el as HTMLElement).animate !== 'function') return;
  const y = opts.y ?? 0;
  (el as HTMLElement).animate(
    y ? [{ opacity: 0, transform: `translateY(${y}px)` }, { opacity: 1, transform: 'none' }] : [{ opacity: 0.001 }, { opacity: 1 }],
    { duration: opts.duration ?? 130, easing: EASE_OUT }
  );
}

// Back/forward keeps the browser's scroll position; any other navigation
// starts the new page at the top instead of wherever the old one was.
let popped = false;
if (typeof window !== 'undefined') {
  window.addEventListener('popstate', () => {
    popped = true;
    setTimeout(() => (popped = false), 0);
  });
}

const PLACEHOLDER = '.loading-block, .skeleton-rows';

/**
 * Page transitions for a content area: one short fade per page. A page that is
 * ready fades in when the path changes; one that still loads does so when its
 * data arrives. The fade has to start before the browser paints the new page,
 * or it shows for a frame, vanishes and fades in again.
 */
export function usePageMotion<T extends HTMLElement>(key: unknown) {
  const ref = useRef<T>(null);
  const first = useRef(true);
  const last = useRef(0);
  useLayoutEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    if (!popped) window.scrollTo({ top: 0 });
    // The routes inside render right after this, still before the paint.
    queueMicrotask(() => {
      if (!ref.current || ref.current.querySelector(PLACEHOLDER)) return;
      last.current = performance.now();
      enter(ref.current);
    });
  }, [key]);
  useEffect(() => {
    const el = ref.current;
    if (!el || typeof MutationObserver === 'undefined') return;
    const isPlaceholder = (n: Node) => n instanceof HTMLElement && (n.matches(PLACEHOLDER) || !!n.querySelector(PLACEHOLDER));
    const obs = new MutationObserver((records) => {
      for (const r of records) {
        if ([...r.removedNodes].some(isPlaceholder)) {
          const now = performance.now();
          if (now - last.current > 250) {
            last.current = now;
            const target = r.target as HTMLElement;
            enter(target === el ? el : target);
          }
          return;
        }
      }
    });
    obs.observe(el, { childList: true, subtree: true });
    return () => obs.disconnect();
  }, []);
  return ref;
}

/** Replays `enter` on the returned ref whenever `key` changes (not on first mount unless `initial`). */
export function useEnterOn<T extends HTMLElement>(key: unknown, initial = false) {
  const ref = useRef<T>(null);
  const first = useRef(true);
  useLayoutEffect(() => {
    if (first.current) {
      first.current = false;
      if (!initial) return;
    }
    enter(ref.current);
  }, [key]);
  return ref;
}

/** Tween a number toward `target` with an ease-out curve; jumps when motion is reduced. */
export function useTween(target: number | null | undefined, duration = 450): number | null {
  const [v, setV] = useState<number | null>(target ?? null);
  const cur = useRef<number | null>(target ?? null);
  useEffect(() => {
    if (target === null || target === undefined || !isFinite(target)) {
      cur.current = target ?? null;
      setV(cur.current);
      return;
    }
    const from = cur.current;
    if (from === null || reducedMotion() || from === target || document.visibilityState !== 'visible') {
      cur.current = target;
      setV(target);
      return;
    }
    let raf = 0;
    const t0 = performance.now();
    const step = (now: number) => {
      const p = Math.min(1, (now - t0) / duration);
      const e = 1 - Math.pow(1 - p, 3);
      cur.current = from + (target - from) * e;
      setV(cur.current);
      if (p < 1) raf = requestAnimationFrame(step);
    };
    raf = requestAnimationFrame(step);
    return () => cancelAnimationFrame(raf);
  }, [target, duration]);
  return v;
}

/** Renders a tweened number through `format`. */
export function Tween({ value, format, duration }: { value: number | null | undefined; format: (n: number) => string; duration?: number }) {
  const v = useTween(value, duration);
  return <>{v === null ? '—' : format(v)}</>;
}
