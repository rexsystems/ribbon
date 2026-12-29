import { useMemo, useState } from 'preact/hooks';
import { eggLibrary, LibraryEgg } from '@/api/admin';
import { invalidate, useApi } from '@/lib/hooks';
import { plural } from '@/lib/format';
import { toast } from '@/lib/toast';
import { Badge, Button, Checkbox, Empty, ErrorBlock, FormModal, SearchInput, SkeletonRows } from '@/components/ui';

/** Pick from the eggs that come with the panel and add them. */
export function EggLibrary({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { data, error, reload } = useApi(open ? 'admin:egg-library' : null, eggLibrary.list);
  const [q, setQ] = useState('');
  const [picked, setPicked] = useState<Set<string>>(new Set());

  const groups = useMemo(() => {
    const words = q.toLowerCase().split(/\s+/).filter(Boolean);
    const out = new Map<string, LibraryEgg[]>();
    for (const e of data || []) {
      const text = `${e.name} ${e.nest} ${e.description || ''}`.toLowerCase();
      if (words.every((w) => text.includes(w))) out.set(e.nest, [...(out.get(e.nest) || []), e]);
    }
    return [...out].map(([nest, eggs]) => ({ nest, eggs: eggs.sort((a, b) => a.name.localeCompare(b.name)) }));
  }, [data, q]);

  const set = (keys: string[], on: boolean) =>
    setPicked((p) => {
      const n = new Set(p);
      keys.forEach((k) => (on ? n.add(k) : n.delete(k)));
      return n;
    });
  const close = () => {
    setPicked(new Set());
    setQ('');
    onClose();
  };

  return (
    <FormModal
      open={open}
      onClose={close}
      title="Egg library"
      size="wide"
      submitLabel={picked.size ? `Add ${plural(picked.size, 'egg')}` : 'Add eggs'}
      disabled={!picked.size}
      onSubmit={async () => {
        const n = await eggLibrary.add([...picked]);
        invalidate('admin:nests');
        invalidate('admin:egg-library');
        toast(`Added ${plural(n, 'egg')}.`);
      }}
    >
      <SearchInput value={q} onValue={setQ} placeholder="Search eggs" />
      <ErrorBlock error={error} retry={reload} />
      <div class="egg-library">
        {!data && !error ? <SkeletonRows /> : null}
        {data && !groups.length ? <Empty title="No eggs match" /> : null}
        {groups.map(({ nest, eggs }) => {
          const free = eggs.filter((e) => !e.installed).map((e) => e.key);
          const all = free.length > 0 && free.every((k) => picked.has(k));
          return (
            <section key={nest}>
              <div class="egg-library-head">
                <h3>{nest}</h3>
                {free.length ? (
                  <Button size="sm" variant="ghost" onClick={() => set(free, !all)}>
                    {all ? 'Clear' : `Select all ${free.length}`}
                  </Button>
                ) : null}
              </div>
              <div class="egg-library-grid">
                {eggs.map((e) => (
                  <div class="egg-library-item" key={e.key}>
                    <Checkbox checked={e.installed || picked.has(e.key)} disabled={e.installed} onChange={(on) => set([e.key], on)} label={<>{e.name} {e.installed ? <Badge>Added</Badge> : null}</>} desc={e.description ? <span class="clamp-2" title={e.description}>{e.description}</span> : undefined} />
                  </div>
                ))}
              </div>
            </section>
          );
        })}
      </div>
    </FormModal>
  );
}
