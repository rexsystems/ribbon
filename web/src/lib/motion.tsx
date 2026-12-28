import { useEffect, useRef, useState } from 'preact/hooks';

// Tiny motion helpers. Everything here animates transform/opacity only, never blocks
// input and turns itself off when the user asks for reduced motion.
const mq = typeof matchMedia === 'function' ? matchMedia('(prefers-reduced-motion: reduce)') : null;
export const reducedMotion = () => !!mq?.matches;

export const EASE_OUT = 'cubic-bezier(0.22, 1, 0.36, 1)';

/** Soft fade-and-rise on an element (route changes, panels). */
export function enter(el: Element | null | undefined, opts: { y?: number; duration?: number } = {}) {
  if (!el || reducedMotion() || typeof (el as HTMLElement).animate !== 'function') return;
  (el as HTMLElement).animate(
    [
      { opacity: 0, transform: `translateY(${opts.y ?? 6}px)` },
      { opacity: 1, transform: 'none' },
    ],
    { duration: opts.duration ?? 220, easing: EASE_OUT }
  );
}

/** Replays `enter` on the returned ref whenever `key` changes (not on first mount unless `initial`). */
export function useEnterOn<T extends HTMLElement>(key: unknown, initial = false) {
  const ref = useRef<T>(null);
  const first = useRef(true);
  useEffect(() => {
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
