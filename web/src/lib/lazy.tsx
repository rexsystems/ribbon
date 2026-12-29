import { ComponentType } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import { Loading, ErrorBlock } from '@/components/ui';

/** Code-split a component without pulling in preact/compat. */
export function lazy<P extends object>(loader: () => Promise<{ default: ComponentType<P> }>): ComponentType<P> & { preload: () => void } {
  let Comp: ComponentType<P> | null = null;
  let promise: Promise<void> | null = null;
  let failure: unknown = null;
  const load = () => {
    if (!promise)
      promise = loader()
        .then((m) => {
          Comp = m.default;
        })
        .catch((e) => {
          failure = e;
          promise = null;
        });
    return promise;
  };
  function Lazy(props: P) {
    const [, force] = useState(0);
    useEffect(() => {
      if (Comp) return;
      let alive = true;
      load().then(() => alive && force((n) => n + 1));
      return () => {
        alive = false;
      };
    }, []);
    if (Comp) return <Comp {...props} />;
    if (failure) return <div class="container"><ErrorBlock error={new Error('Failed to load this page. Reload to try again.')} retry={() => location.reload()} /></div>;
    return <Loading />;
  }
  /** Fetch the code ahead of time, so opening the page doesn't wait for it. */
  Lazy.preload = () => void load();
  return Lazy;
}
