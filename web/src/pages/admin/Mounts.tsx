import { useEffect, useState } from 'preact/hooks';
import { Link, useLocation } from 'wouter-preact';
import { Plus, FolderTree, Trash2, X } from 'lucide-preact';
import { mounts as api, Mount } from '@/api/admin';
import { rel } from '@/api/fractal';
import { useApi, useTitle } from '@/lib/hooks';
import { toast } from '@/lib/toast';
import { Badge, Button, ConfirmModal, Empty, ErrorBlock, FormModal, Input, Loading, PageHead, Panel, Select, Switch, useForm } from '@/components/ui';
import { useNodes, useNestsWithEggs } from './shared-server';

type MountForm = { name: string; description: string; source: string; target: string; read_only: boolean; user_mountable: boolean };
const blank: MountForm = { name: '', description: '', source: '', target: '', read_only: false, user_mountable: false };

function MountFields({ f }: { f: ReturnType<typeof useForm<MountForm>> }) {
  const v = f.values;
  return (
    <div class="form-grid">
      <Input label="Name" value={v.name} onValue={f.set('name')} error={f.errors.name} required />
      <Input label="Description" value={v.description} onValue={f.set('description')} error={f.errors.description} />
      <Input label="Source (on the node)" value={v.source} onValue={f.set('source')} error={f.errors.source} mono required placeholder="/srv/shared" />
      <Input label="Target (in the container)" value={v.target} onValue={f.set('target')} error={f.errors.target} mono required placeholder="/home/container/shared" />
      <Switch checked={v.read_only} onChange={f.set('read_only')} label="Read only" />
      <Switch checked={v.user_mountable} onChange={f.set('user_mountable')} label="Users can mount it themselves" />
    </div>
  );
}

export function MountsList() {
  useTitle('Mounts');
  const [, navigate] = useLocation();
  const { data, error, loading, reload } = useApi('admin:mounts:list', () => api.list({ include: 'eggs,nodes,servers' }));
  const [open, setOpen] = useState(false);
  const f = useForm<MountForm>(blank);
  return (
    <div>
      <PageHead
        title="Mounts"
        sub="Share directories from a node with server containers."
        actions={
          <Button variant="primary" onClick={() => (f.setValues(blank), setOpen(true))}>
            <Plus /> New mount
          </Button>
        }
      />
      <ErrorBlock error={error} retry={reload} />
      <Panel flush>
        {loading && !data ? (
          <Loading />
        ) : !data?.items.length ? (
          <Empty title="No mounts" icon={<FolderTree />} />
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Source</th>
                  <th>Target</th>
                  <th class="num">Eggs</th>
                  <th class="num">Nodes</th>
                  <th class="num">Servers</th>
                </tr>
              </thead>
              <tbody>
                {data.items.map((m) => (
                  <tr key={m.id}>
                    <td>
                      <Link href={`/admin/mounts/${m.id}`} class="cell-link">
                        {m.name}
                      </Link>
                      {m.read_only ? <Badge>read only</Badge> : null}
                    </td>
                    <td class="mono small">{m.source}</td>
                    <td class="mono small">{m.target}</td>
                    <td class="num">{rel(m, 'eggs').length}</td>
                    <td class="num">{rel(m, 'nodes').length}</td>
                    <td class="num">{rel(m, 'servers').length}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Panel>
      <FormModal
        open={open}
        onClose={() => setOpen(false)}
        size="wide"
        title="New mount"
        submitLabel="Create mount"
        onSubmit={async () => {
          const m = await api.create({ ...f.values, description: f.values.description || null });
          navigate(`/admin/mounts/${m.id}`);
        }}
      >
        <MountFields f={f} />
      </FormModal>
    </div>
  );
}

export function MountView({ id }: { id: number }) {
  const [, navigate] = useLocation();
  const { data: m, error, loading, reload, mutate } = useApi(`admin:mount:${id}`, () => api.get(id, 'eggs,nodes,servers'));
  useTitle(m ? `${m.name} · Mounts` : 'Mount');
  const f = useForm<MountForm>(blank);
  const nodes = useNodes();
  const nests = useNestsWithEggs();
  const [addEgg, setAddEgg] = useState('');
  const [addNode, setAddNode] = useState('');
  const [del, setDel] = useState(false);
  useEffect(() => {
    if (m) f.setValues({ name: m.name, description: m.description || '', source: m.source, target: m.target, read_only: m.read_only, user_mountable: m.user_mountable });
  }, [m?.id]);
  if (loading && !m) return <Loading />;
  if (!m) return <ErrorBlock error={error} retry={reload} />;
  const eggs = rel<any>(m, 'eggs');
  const mNodes = rel<any>(m, 'nodes');
  const allEggs = (nests.data || []).flatMap((n) => n.eggs.map((e) => ({ ...e, nestName: n.nest.name })));
  const act = async (fn: () => Promise<unknown>) => {
    try {
      await fn();
      await reload();
    } catch (e) {
      toast.error(e);
    }
  };
  return (
    <div class="stack">
      <PageHead
        back={{ href: '/admin/mounts', label: 'Mounts' }}
        title={m.name}
        sub={<span class="mono">{`${m.source} → ${m.target}`}</span>}
        actions={
          <Button variant="danger" onClick={() => setDel(true)}>
            <Trash2 /> Delete
          </Button>
        }
      />
      <form
        onSubmit={f.submit(async (v) => {
          const n = await api.update(id, { ...v, description: v.description || null } as Partial<Mount>);
          mutate((p) => ({ ...p!, ...n }));
          toast('Mount saved.');
        })}
      >
        <Panel
          title="Mount"
          footer={
            <Button type="submit" variant="primary" loading={f.busy}>
              Save
            </Button>
          }
        >
          {f.error && !Object.keys(f.errors).length ? <ErrorBlock error={f.error} /> : null}
          <MountFields f={f} />
        </Panel>
      </form>
      <div class="grid-2">
        <Panel title="Eggs" sub="Servers using these eggs can use the mount.">
          <div class="stack-sm">
            <div class="pick-list">
              {eggs.length ? (
                eggs.map((e) => (
                  <span class="alloc-pill" key={e.id}>
                    {e.name}
                    <button class="btn ghost sm icon" aria-label={`Remove ${e.name}`} onClick={() => act(() => api.removeEggs(id, [e.id]))}>
                      <X />
                    </button>
                  </span>
                ))
              ) : (
                <span class="faint small">No eggs linked.</span>
              )}
            </div>
            <div class="row">
              <Select value={addEgg} onValue={setAddEgg} placeholder="Add an egg" options={allEggs.filter((e) => !eggs.some((x) => x.id === e.id)).map((e) => ({ value: e.id, label: `${e.nestName} / ${e.name}` }))} aria-label="Egg to add" />
              <Button disabled={!addEgg} onClick={() => act(() => api.addEggs(id, [Number(addEgg)])).then(() => setAddEgg(''))}>
                Add
              </Button>
            </div>
          </div>
        </Panel>
        <Panel title="Nodes" sub="The source directory must exist on these nodes.">
          <div class="stack-sm">
            <div class="pick-list">
              {mNodes.length ? (
                mNodes.map((n) => (
                  <span class="alloc-pill" key={n.id}>
                    {n.name}
                    <button class="btn ghost sm icon" aria-label={`Remove ${n.name}`} onClick={() => act(() => api.removeNodes(id, [n.id]))}>
                      <X />
                    </button>
                  </span>
                ))
              ) : (
                <span class="faint small">No nodes linked.</span>
              )}
            </div>
            <div class="row">
              <Select value={addNode} onValue={setAddNode} placeholder="Add a node" options={(nodes.data || []).filter((n) => !mNodes.some((x) => x.id === n.id)).map((n) => ({ value: n.id, label: n.name }))} aria-label="Node to add" />
              <Button disabled={!addNode} onClick={() => act(() => api.addNodes(id, [Number(addNode)])).then(() => setAddNode(''))}>
                Add
              </Button>
            </div>
          </div>
        </Panel>
      </div>
      <ConfirmModal
        open={del}
        onClose={() => setDel(false)}
        title="Delete mount"
        confirmLabel="Delete"
        onConfirm={async () => {
          await api.remove(id);
          navigate('/admin/mounts');
        }}
      >
        <strong>{m.name}</strong> will be removed from every server using it.
      </ConfirmModal>
    </div>
  );
}

