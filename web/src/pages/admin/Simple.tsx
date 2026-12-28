import { useEffect, useState } from 'preact/hooks';
import { Plus, Pencil, Trash2, MapPin, Database } from 'lucide-preact';
import { locations as locApi, databaseHosts as dbApi, nodes as nodesApi, Location, DatabaseHost } from '@/api/admin';
import { useApi, useTitle } from '@/lib/hooks';
import { toast } from '@/lib/toast';
import { rel } from '@/api/fractal';
import { Button, ConfirmModal, Empty, ErrorBlock, FormModal, Input, Loading, PageHead, Pager, Panel, SearchInput, Select, Textarea } from '@/components/ui';
import { useListParams } from './common';

// ---------- locations ----------
export function Locations() {
  useTitle('Locations');
  const lp = useListParams();
  const { data, error, loading, reload } = useApi(`admin:locations:${lp.page}:${lp.q}`, () => locApi.list({ page: lp.page, search: lp.q || undefined, searchField: 'short', include: 'nodes,servers' }));
  const [edit, setEdit] = useState<Location | 'new' | null>(null);
  const [del, setDel] = useState<Location | null>(null);
  const [short, setShort] = useState('');
  const [long, setLong] = useState('');
  useEffect(() => {
    if (edit) {
      setShort(edit === 'new' ? '' : edit.short);
      setLong(edit === 'new' ? '' : edit.long || '');
    }
  }, [edit]);
  return (
    <div>
      <PageHead
        title="Locations"
        sub="Group nodes by region or datacenter."
        actions={
          <>
            <SearchInput value={lp.query} onValue={lp.setQuery} placeholder="Search short code" />
            <Button variant="primary" onClick={() => setEdit('new')}>
              <Plus /> New location
            </Button>
          </>
        }
      />
      <ErrorBlock error={error} retry={reload} />
      <Panel flush>
        {loading && !data ? (
          <Loading />
        ) : !data?.items.length ? (
          <Empty title="No locations" icon={<MapPin />}>
            Create a location before adding nodes.
          </Empty>
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th class="shrink">ID</th>
                  <th>Short code</th>
                  <th>Description</th>
                  <th class="num">Nodes</th>
                  <th class="num">Servers</th>
                  <th class="shrink" />
                </tr>
              </thead>
              <tbody>
                {data.items.map((l) => (
                  <tr key={l.id}>
                    <td class="shrink faint">{l.id}</td>
                    <td class="mono">{l.short}</td>
                    <td>{l.long || <span class="faint">—</span>}</td>
                    <td class="num">{rel(l, 'nodes').length}</td>
                    <td class="num">{rel(l, 'servers').length}</td>
                    <td class="shrink">
                      <div class="actions">
                        <Button size="sm" variant="ghost" icon aria-label="Edit" onClick={() => setEdit(l)}>
                          <Pencil />
                        </Button>
                        <Button size="sm" variant="ghost" icon aria-label="Delete" onClick={() => setDel(l)}>
                          <Trash2 />
                        </Button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        {data ? <Pager page={data.pagination.current_page} totalPages={data.pagination.total_pages} total={data.pagination.total} onPage={lp.setPage} /> : null}
      </Panel>
      <FormModal
        open={!!edit}
        onClose={() => setEdit(null)}
        title={edit === 'new' ? 'New location' : 'Edit location'}
        onSubmit={async () => {
          if (edit === 'new') await locApi.create({ short: short.trim(), long: long.trim() || null });
          else await locApi.update(edit!.id, { short: short.trim(), long: long.trim() || null });
          reload();
        }}
      >
        <Input label="Short code" value={short} onValue={setShort} required mono maxLength={60} placeholder="eu-west" />
        <Textarea label="Description" value={long} onValue={setLong} rows={2} />
      </FormModal>
      <ConfirmModal
        open={!!del}
        onClose={() => setDel(null)}
        title="Delete location"
        confirmLabel="Delete"
        onConfirm={async () => {
          await locApi.remove(del!.id);
          reload();
          toast('Location deleted.');
        }}
      >
        <span class="mono">{del?.short}</span> will be deleted. Locations with nodes cannot be deleted.
      </ConfirmModal>
    </div>
  );
}

// ---------- database hosts ----------
export function DatabaseHosts() {
  useTitle('Database hosts');
  const { data, error, loading, reload } = useApi('admin:dbhosts', () => dbApi.list({ include: 'databases' }));
  const nodeList = useApi('admin:nodes:all', () => nodesApi.all());
  const [edit, setEdit] = useState<DatabaseHost | 'new' | null>(null);
  const [del, setDel] = useState<DatabaseHost | null>(null);
  const [form, setForm] = useState({ name: '', host: '', port: '3306', username: '', password: '', node_id: '' });
  useEffect(() => {
    if (!edit) return;
    if (edit === 'new') setForm({ name: '', host: '', port: '3306', username: '', password: '', node_id: '' });
    else setForm({ name: edit.name, host: edit.host, port: String(edit.port), username: edit.username, password: '', node_id: String(edit.node_id ?? edit.node ?? '') });
  }, [edit]);
  const set = (k: keyof typeof form) => (v: string) => setForm((p) => ({ ...p, [k]: v }));
  const nodeName = (id: number | null | undefined) => (id ? nodeList.data?.find((n) => n.id === id)?.name ?? `#${id}` : 'Any');
  return (
    <div>
      <PageHead
        title="Database hosts"
        sub="MySQL or MariaDB servers where server databases are created."
        actions={
          <Button variant="primary" onClick={() => setEdit('new')}>
            <Plus /> New host
          </Button>
        }
      />
      <ErrorBlock error={error} retry={reload} />
      <Panel flush>
        {loading && !data ? (
          <Loading />
        ) : !data?.items.length ? (
          <Empty title="No database hosts" icon={<Database />}>
            Add a host so users can create databases for their servers.
          </Empty>
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Host</th>
                  <th>Username</th>
                  <th class="hide-sm">Linked node</th>
                  <th class="num">Databases</th>
                  <th class="shrink" />
                </tr>
              </thead>
              <tbody>
                {data.items.map((h) => (
                  <tr key={h.id}>
                    <td>{h.name}</td>
                    <td class="mono">
                      {h.host}:{h.port}
                    </td>
                    <td class="mono">{h.username}</td>
                    <td class="hide-sm">{nodeName(h.node_id ?? h.node)}</td>
                    <td class="num">{rel(h, 'databases').length}</td>
                    <td class="shrink">
                      <div class="actions">
                        <Button size="sm" variant="ghost" icon aria-label="Edit" onClick={() => setEdit(h)}>
                          <Pencil />
                        </Button>
                        <Button size="sm" variant="ghost" icon aria-label="Delete" onClick={() => setDel(h)}>
                          <Trash2 />
                        </Button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Panel>
      <FormModal
        open={!!edit}
        onClose={() => setEdit(null)}
        size="wide"
        title={edit === 'new' ? 'New database host' : 'Edit database host'}
        onSubmit={async () => {
          const body: Record<string, any> = { name: form.name.trim(), host: form.host.trim(), port: Number(form.port), username: form.username.trim(), node_id: form.node_id ? Number(form.node_id) : null };
          if (form.password) body.password = form.password;
          if (edit === 'new') await dbApi.create(body);
          else await dbApi.update(edit!.id, body);
          reload();
          toast('Database host saved.');
        }}
      >
        <div class="form-grid">
          <Input label="Name" value={form.name} onValue={set('name')} required />
          <Select label="Linked node" value={form.node_id} onValue={set('node_id')} placeholder="None (any node)" options={(nodeList.data || []).map((n) => ({ value: n.id, label: n.name }))} help="Servers on this node use this host by default." />
          <Input label="Host" value={form.host} onValue={set('host')} required mono placeholder="127.0.0.1" />
          <Input label="Port" type="number" value={form.port} onValue={set('port')} required />
          <Input label="Username" value={form.username} onValue={set('username')} required mono help="Needs permission to create users and databases." />
          <Input label="Password" type="password" value={form.password} onValue={set('password')} required={edit === 'new'} placeholder={edit === 'new' ? '' : 'Unchanged'} autoComplete="new-password" />
        </div>
      </FormModal>
      <ConfirmModal
        open={!!del}
        onClose={() => setDel(null)}
        title="Delete database host"
        confirmLabel="Delete"
        onConfirm={async () => {
          await dbApi.remove(del!.id);
          reload();
        }}
      >
        <strong>{del?.name}</strong> will be removed. Hosts that still have databases cannot be deleted.
      </ConfirmModal>
    </div>
  );
}
