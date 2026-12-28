import { useEffect, useRef, useState } from 'preact/hooks';
import { Plus, Star, Trash2, Network as NetIcon } from 'lucide-preact';
import { network, Allocation } from '@/api/client';
import { useServer } from './context';
import { useApi, useTitle } from '@/lib/hooks';
import { toast } from '@/lib/toast';
import { Badge, Button, ConfirmModal, CopyButton, Empty, ErrorBlock, Loading, PageHead, Panel } from '@/components/ui';

export default function NetworkPage() {
  const { id, data, can, mutate: mutateServer } = useServer();
  useTitle(`${data.server.name} · Network`);
  const { data: list, error, loading, reload, mutate } = useApi(`allocs:${id}`, () => network.list(id));
  const [busy, setBusy] = useState(false);
  const [del, setDel] = useState<Allocation | null>(null);
  const limit = data.server.feature_limits.allocations;
  const count = list?.length ?? 0;

  const setLocal = (a: Allocation) => {
    mutate((prev) => (prev || []).map((x) => (x.id === a.id ? a : a.is_default ? { ...x, is_default: false } : x)));
    mutateServer((p) => ({ ...p, allocations: p.allocations.map((x) => (x.id === a.id ? a : a.is_default ? { ...x, is_default: false } : x)) }));
  };

  return (
    <div>
      <PageHead
        title="Network"
        sub={`${count} of ${limit || 'no extra'} allocations used. The primary allocation is the address players connect to.`}
        actions={
          can('allocation.create') && limit > 0 ? (
            <Button
              variant="primary"
              loading={busy}
              disabled={count >= limit}
              onClick={async () => {
                setBusy(true);
                try {
                  const a = await network.add(id);
                  mutate((prev) => [...(prev || []), a]);
                  toast(`Added ${a.ip_alias || a.ip}:${a.port}.`);
                } catch (e) {
                  toast.error(e);
                } finally {
                  setBusy(false);
                }
              }}
            >
              <Plus /> Add allocation
            </Button>
          ) : null
        }
      />
      <ErrorBlock error={error} retry={reload} />
      <Panel flush>
        {loading && !list ? (
          <Loading />
        ) : !list?.length ? (
          <Empty title="No allocations" icon={<NetIcon />} />
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Address</th>
                  <th class="num">Port</th>
                  <th>Notes</th>
                  <th class="shrink" />
                </tr>
              </thead>
              <tbody>
                {list.map((a) => (
                  <tr key={a.id}>
                    <td>
                      <div class="row">
                        <span class="mono">{a.ip_alias || a.ip}</span>
                        <CopyButton text={`${a.ip_alias || a.ip}:${a.port}`} label="Copy address" />
                      </div>
                      {a.ip_alias ? <div class="faint xs mono">{a.ip}</div> : null}
                    </td>
                    <td class="num mono">{a.port}</td>
                    <td style={{ width: '45%' }}>
                      <NotesInput a={a} disabled={!can('allocation.update')} onSaved={setLocal} />
                    </td>
                    <td class="shrink">
                      <div class="actions">
                        {a.is_default ? (
                          <Badge kind="accent">Primary</Badge>
                        ) : (
                          <>
                            {can('allocation.update') ? (
                              <Button
                                size="sm"
                                variant="ghost"
                                onClick={async () => {
                                  try {
                                    setLocal(await network.primary(id, a.id));
                                  } catch (e) {
                                    toast.error(e);
                                  }
                                }}
                              >
                                <Star /> Make primary
                              </Button>
                            ) : null}
                            {can('allocation.delete') ? (
                              <Button size="sm" variant="ghost" icon aria-label="Remove allocation" onClick={() => setDel(a)}>
                                <Trash2 />
                              </Button>
                            ) : null}
                          </>
                        )}
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Panel>
      <ConfirmModal
        open={!!del}
        onClose={() => setDel(null)}
        title="Remove allocation"
        confirmLabel="Remove"
        onConfirm={async () => {
          await network.remove(id, del!.id);
          mutate((prev) => (prev || []).filter((x) => x.id !== del!.id));
        }}
      >
        Port <span class="mono">{del?.port}</span> will be removed from this server.
      </ConfirmModal>
    </div>
  );
}

function NotesInput({ a, disabled, onSaved }: { a: Allocation; disabled: boolean; onSaved: (a: Allocation) => void }) {
  const { id } = useServer();
  const [v, setV] = useState(a.notes || '');
  const [state, setState] = useState<'idle' | 'saving' | 'saved'>('idle');
  const t = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => setV(a.notes || ''), [a.notes]);
  const save = async () => {
    if ((a.notes || '') === v) return;
    setState('saving');
    try {
      onSaved(await network.notes(id, a.id, v.trim() || null));
      setState('saved');
      clearTimeout(t.current);
      t.current = setTimeout(() => setState('idle'), 1500);
    } catch (e) {
      setState('idle');
      toast.error(e);
    }
  };
  return (
    <div class="row">
      <input class="input sm" value={v} disabled={disabled} placeholder="Add a note" aria-label="Notes" onInput={(e) => setV((e.target as HTMLInputElement).value)} onBlur={save} onKeyDown={(e) => e.key === 'Enter' && (e.target as HTMLInputElement).blur()} />
      <span class="xs faint" style={{ width: 44 }}>
        {state === 'saving' ? 'Saving' : state === 'saved' ? 'Saved' : ''}
      </span>
    </div>
  );
}
