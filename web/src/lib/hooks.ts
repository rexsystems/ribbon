import { useCallback, useEffect, useRef, useState } from 'preact/hooks';
import { config } from './store';

// A tiny stale-while-revalidate cache shared across pages.
const cache = new Map<string, unknown>();
const listeners = new Map<string, Set<() => void>>();

export function invalidate(prefix: string) {
  for (const key of [...cache.keys()]) if (key.startsWith(prefix)) cache.delete(key);
  for (const [key, set] of listeners) if (key.startsWith(prefix)) set.forEach((fn) => fn());
}

// Lists made in one place (a location in another tab, an egg in another page)
// show up everywhere else: every mounted useApi refetches when the tab comes
// back into view, and right away when another tab of the panel changed
// something. Data is swapped in place, so forms keep what was typed and
// selected, and nothing flashes because the cached copy stays on screen.
let lastRefresh = 0;
export function refreshAll(force = false) {
  const now = Date.now();
  if (!force && now - lastRefresh < 2000) return;
  lastRefresh = now;
  for (const set of listeners.values()) set.forEach((fn) => fn());
}

const channel: BroadcastChannel | null = typeof BroadcastChannel !== 'undefined' ? new BroadcastChannel('ribbon-data') : null;
let notifyTimer: ReturnType<typeof setTimeout> | null = null;
/** Called after a successful change: tell the panel's other tabs to refetch. */
export function notifyChanged() {
  if (!channel || notifyTimer) return;
  notifyTimer = setTimeout(() => {
    notifyTimer = null;
    channel.postMessage('changed');
  }, 150);
}

if (typeof window !== 'undefined') {
  channel?.addEventListener('message', () => refreshAll(true));
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') refreshAll();
  });
  window.addEventListener('focus', () => refreshAll());
}

export function setCache<T>(key: string, value: T) {
  cache.set(key, value);
}

export interface ApiState<T> {
  data: T | undefined;
  error: unknown;
  loading: boolean;
  reload: () => Promise<void>;
  mutate: (next: T | ((prev: T | undefined) => T)) => void;
}

export function useApi<T>(key: string | null, fetcher: () => Promise<T>, opts: { interval?: number } = {}): ApiState<T> {
  const [data, setData] = useState<T | undefined>(() => (key ? (cache.get(key) as T | undefined) : undefined));
  const [error, setError] = useState<unknown>(null);
  const [loading, setLoading] = useState<boolean>(() => !!key && !cache.has(key));
  const fetcherRef = useRef(fetcher);
  fetcherRef.current = fetcher;
  const keyRef = useRef(key);
  keyRef.current = key;

  const load = useCallback(async () => {
    const k = keyRef.current;
    if (!k) return;
    if (!cache.has(k)) setLoading(true);
    try {
      const d = await fetcherRef.current();
      if (keyRef.current !== k) return;
      cache.set(k, d);
      setData(d);
      setError(null);
    } catch (e) {
      if (keyRef.current !== k) return;
      setError(e);
    } finally {
      if (keyRef.current === k) setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!key) {
      setData(undefined);
      setLoading(false);
      return;
    }
    setData(cache.get(key) as T | undefined);
    setError(null);
    load();
    let set = listeners.get(key);
    if (!set) listeners.set(key, (set = new Set()));
    const fn = () => load();
    set.add(fn);
    return () => {
      set!.delete(fn);
    };
  }, [key]);

  useEffect(() => {
    if (!opts.interval || !key) return;
    const t = setInterval(() => {
      if (document.visibilityState === 'visible') load();
    }, opts.interval);
    return () => clearInterval(t);
  }, [key, opts.interval]);

  const mutate = useCallback((next: T | ((prev: T | undefined) => T)) => {
    setData((prev) => {
      const v = typeof next === 'function' ? (next as (p: T | undefined) => T)(prev) : next;
      if (keyRef.current) cache.set(keyRef.current, v);
      return v;
    });
  }, []);

  return { data, error, loading, reload: load, mutate };
}

export function useTitle(title: string | undefined | null) {
  useEffect(() => {
    const site = config.value.name || 'Ribbon';
    document.title = title ? `${title} · ${site}` : site;
  }, [title]);
}

export function useDebounced<T>(value: T, ms = 250): T {
  const [v, setV] = useState(value);
  useEffect(() => {
    const t = setTimeout(() => setV(value), ms);
    return () => clearTimeout(t);
  }, [value, ms]);
  return v;
}

export function useInterval(fn: () => void, ms: number | null) {
  const ref = useRef(fn);
  ref.current = fn;
  useEffect(() => {
    if (ms === null) return;
    const t = setInterval(() => ref.current(), ms);
    return () => clearInterval(t);
  }, [ms]);
}

/** Run an async action with a busy flag and error capture. */
export function useAction<A extends unknown[], R>(fn: (...args: A) => Promise<R>) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const run = useCallback(
    async (...args: A): Promise<R | undefined> => {
      setBusy(true);
      setError(null);
      try {
        return await fn(...args);
      } catch (e) {
        setError(e);
        return undefined;
      } finally {
        setBusy(false);
      }
    },
    [fn]
  );
  return { run, busy, error, setError };
}

export function useClickOutside(ref: { current: HTMLElement | null }, onOutside: () => void, active = true) {
  useEffect(() => {
    if (!active) return;
    const h = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) onOutside();
    };
    const k = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onOutside();
    };
    document.addEventListener('mousedown', h);
    document.addEventListener('keydown', k);
    return () => {
      document.removeEventListener('mousedown', h);
      document.removeEventListener('keydown', k);
    };
  }, [active]);
}
