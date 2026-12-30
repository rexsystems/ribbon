import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { Link, Route, Switch, useLocation } from 'wouter-preact';
import { ExternalLink, Plus, Trash2, RotateCw, KeyRound } from 'lucide-preact';
import { servers as api, databaseHosts as dbHostApi, mounts as mountsApi, AdminServer, AdminUser, Mount } from '@/api/admin';
import { rel, relOne } from '@/api/fractal';
import { useApi, useTitle, invalidate } from '@/lib/hooks';
import { ApiError } from '@/lib/http';
import { toast } from '@/lib/toast';
import { mb } from '@/lib/format';
import { Alert, Button, Checkbox, ConfirmModal, Empty, ErrorBlock, FormModal, Input, Loading, PageHead, Panel, Select, Tabs, Textarea, CodeBox, Switch as Toggle } from '@/components/ui';
import { UserPicker, num } from './common';
import { AllocationPicker, ImagePicker, VariableInputs, eggVars, useNestsWithEggs, useNodes } from './shared-server';
import { adminStatus } from './Servers';
import { WorkProgress } from '@/components/WorkProgress';

const INCLUDE = 'user,node,allocations,egg,nest,variables,location';

export default function ServerView({ id }: { id: number }) {
  const { data: s, error, loading, reload, mutate } = useApi(`admin:server:${id}`, () => api.get(id, INCLUDE));
  useTitle(s ? `${s.name} · Servers` : 'Server');
  if (loading && !s) return <Loading />;
  if (!s) return <ErrorBlock error={error} retry={reload} />;
  const base = `/admin/servers/${id}`;
  const update = (n: AdminServer) => mutate((p) => ({ ...p!, ...n, relationships: { ...(p?.relationships || {}), ...(n.relationships || {}) } }));
  return (
    <div>
      <PageHead
        back={{ href: '/admin/servers', label: 'Servers' }}
        title={
          <span class="row">
            {s.name} {adminStatus(s)}
          </span>
        }
        sub={<span class="mono">{s.uuid}</span>}
        actions={
          <Link href={`/server/${s.identifier}`} class="btn">
            <ExternalLink /> Open server
          </Link>
        }
      />
      <TransferStatus id={id} reload={reload} />
      <Tabs
        items={[
          { href: base, label: 'About', exact: true },
          { href: `${base}/details`, label: 'Details' },
          { href: `${base}/build`, label: 'Build' },
          { href: `${base}/startup`, label: 'Startup' },
          { href: `${base}/databases`, label: 'Databases' },
          { href: `${base}/mounts`, label: 'Mounts' },
          { href: `${base}/manage`, label: 'Manage' },
          { href: `${base}/delete`, label: 'Delete' },
        ]}
      />
      <Switch>
        <Route path={base}>
          <About s={s} />
        </Route>
        <Route path={`${base}/details`}>
          <Details s={s} onSaved={(n) => (update(n), reload())} />
        </Route>
        <Route path={`${base}/build`}>
          <Build s={s} onSaved={(n) => (update(n), reload())} />
        </Route>
        <Route path={`${base}/startup`}>
          <Startup s={s} onSaved={(n) => (update(n), reload())} />
        </Route>
        <Route path={`${base}/databases`}>
          <Databases s={s} />
        </Route>
        <Route path={`${base}/mounts`}>
          <Mounts s={s} />
        </Route>
        <Route path={`${base}/manage`}>
          <Manage s={s} reload={reload} />
        </Route>
        <Route path={`${base}/delete`}>
          <Delete s={s} />
        </Route>
      </Switch>
    </div>
  );
}

/** A move to another node: how far it is, and why it failed. */
function TransferStatus({ id, reload }: { id: number; reload: () => void }) {
  const [running, setRunning] = useState(false);
  const { data: t } = useApi(`admin:server-transfer:${id}`, () => api.transferStatus(id), { interval: running ? 2000 : undefined });
  const seen = useRef<number | null>(null);
  useEffect(() => {
    if (!t) return;
    const now = t.successful === null;
    setRunning(now);
    if (now) seen.current = t.id;
    else if (seen.current === t.id) {
      seen.current = null;
      if (t.successful) toast(`The server is on ${t.new_node_name ?? 'the new node'} now.`);
      reload();
    }
  }, [t]);
  if (!t) return null;
  const node = t.new_node_name ?? `node #${t.new_node}`;
  if (t.successful === null) {
    const work = t.progress?.state === 'running' ? t.progress : null;
    return (
      <div class="mb">
        <Alert kind="info" title={`Moving to ${node}`}>
          The server is offline until this ends.
          {work ? <WorkProgress work={work} label={`Moving to ${node}`} /> : null}
          {t.progress_supported === false ? <div class="xs faint">The old node can't tell how far it is. Update ribbon-wings there to see it.</div> : null}
          {t.progress_supported === null ? <div class="xs faint">The old node isn't answering, so it's unknown how far this is.</div> : null}
        </Alert>
      </div>
    );
  }
  if (t.successful === false && t.progress?.error)
    return (
      <div class="mb">
        <Alert kind="danger" title={`Moving to ${node} failed`}>
          <span style={{ overflowWrap: 'anywhere' }}>{t.progress.error}</span> The server stays on its old node.
        </Alert>
      </div>
    );
  return null;
}

function About({ s }: { s: AdminServer }) {
  const owner = relOne<any>(s, 'user');
  const node = relOne<any>(s, 'node');
  const egg = relOne<any>(s, 'egg');
  const nest = relOne<any>(s, 'nest');
  const allocs = rel<any>(s, 'allocations');
  const primary = allocs.find((a) => a.id === s.allocation);
  return (
    <div class="grid-2">
      <Panel title="Information">
        <dl class="kv">
          <dt>Internal ID</dt>
          <dd>{s.id}</dd>
          <dt>Identifier</dt>
          <dd class="mono">{s.identifier}</dd>
          <dt>External ID</dt>
          <dd class="mono">{s.external_id || '—'}</dd>
          <dt>Owner</dt>
          <dd>{owner ? <Link href={`/admin/users/${owner.id}`}>{`${owner.username} (${owner.email})`}</Link> : `#${s.user}`}</dd>
          <dt>Node</dt>
          <dd>{node ? <Link href={`/admin/nodes/${node.id}`}>{node.name}</Link> : `#${s.node}`}</dd>
          <dt>Address</dt>
          <dd class="mono">{primary ? `${primary.alias || primary.ip}:${primary.port}` : '—'}</dd>
          <dt>Egg</dt>
          <dd>{egg ? <Link href={`/admin/nests/${s.nest}/eggs/${s.egg}`}>{`${nest?.name ?? 'Nest'} / ${egg.name}`}</Link> : `#${s.egg}`}</dd>
          <dt>Image</dt>
          <dd class="mono">{s.container.image}</dd>
          <dt>Installed</dt>
          <dd>{s.container.installed ? 'Yes' : 'No'}</dd>
        </dl>
      </Panel>
      <Panel title="Limits">
        <dl class="kv">
          <dt>Memory</dt>
          <dd>{mb(s.limits.memory)}</dd>
          <dt>Swap</dt>
          <dd>{s.limits.swap === -1 ? 'Unlimited' : s.limits.swap === 0 ? 'Disabled' : mb(s.limits.swap)}</dd>
          <dt>Disk</dt>
          <dd>{mb(s.limits.disk)}</dd>
          <dt>CPU</dt>
          <dd>{s.limits.cpu ? `${s.limits.cpu}%` : 'Unlimited'}</dd>
          <dt>CPU pinning</dt>
          <dd class="mono">{s.limits.threads || '—'}</dd>
          <dt>Block IO</dt>
          <dd>{s.limits.io}</dd>
          <dt>OOM killer</dt>
          <dd>{s.limits.oom_disabled ? 'Disabled' : 'Enabled'}</dd>
          <dt>Databases</dt>
          <dd>{s.feature_limits.databases}</dd>
          <dt>Allocations</dt>
          <dd>{s.feature_limits.allocations}</dd>
          <dt>Backups</dt>
          <dd>{s.feature_limits.backups}</dd>
        </dl>
      </Panel>
    </div>
  );
}

function Details({ s, onSaved }: { s: AdminServer; onSaved: (n: AdminServer) => void }) {
  const ownerRel = relOne<AdminUser>(s, 'user');
  const [owner, setOwner] = useState<AdminUser | null>(ownerRel);
  const [name, setName] = useState(s.name);
  const [desc, setDesc] = useState(s.description || '');
  const [ext, setExt] = useState(s.external_id || '');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const errors = error instanceof ApiError ? error.fields : {};
  return (
    <form
      onSubmit={async (e) => {
        e.preventDefault();
        setBusy(true);
        setError(null);
        try {
          onSaved(await api.details(s.id, { name: name.trim(), user: owner?.id ?? s.user, external_id: ext.trim() || null, description: desc }));
          toast('Details saved.');
        } catch (err) {
          setError(err);
        } finally {
          setBusy(false);
        }
      }}
    >
      <Panel
        title="Server details"
        footer={
          <Button type="submit" variant="primary" loading={busy}>
            Save details
          </Button>
        }
      >
        <div class="stack-sm">
          {error && !Object.keys(errors).length ? <ErrorBlock error={error} /> : null}
          <div class="form-grid">
            <Input label="Name" value={name} onValue={setName} error={errors.name} required />
            <UserPicker value={owner?.id ?? s.user} onChange={setOwner} initial={ownerRel} error={errors.user} />
            <Input label="External ID" value={ext} onValue={setExt} error={errors.external_id} mono />
            <Textarea label="Description" value={desc} onValue={setDesc} error={errors.description} rows={3} fieldClass="full" />
          </div>
        </div>
      </Panel>
    </form>
  );
}

function Build({ s, onSaved }: { s: AdminServer; onSaved: (n: AdminServer) => void }) {
  const allocs = rel<any>(s, 'allocations');
  const [v, setV] = useState({
    cpu: String(s.limits.cpu),
    threads: s.limits.threads || '',
    memory: String(s.limits.memory),
    swap: String(s.limits.swap),
    disk: String(s.limits.disk),
    io: String(s.limits.io),
    oom_disabled: s.limits.oom_disabled,
    databases: String(s.feature_limits.databases),
    allocations: String(s.feature_limits.allocations),
    backups: String(s.feature_limits.backups),
    allocation: s.allocation as number | null,
  });
  const [add, setAdd] = useState<number[]>([]);
  const [remove, setRemove] = useState<number[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const errors = error instanceof ApiError ? error.fields : {};
  const set = <K extends keyof typeof v>(k: K) => (x: (typeof v)[K]) => setV((p) => ({ ...p, [k]: x }));
  const current = allocs.filter((a) => !remove.includes(a.id));
  return (
    <form
      class="stack"
      onSubmit={async (e) => {
        e.preventDefault();
        setBusy(true);
        setError(null);
        try {
          const n = await api.build(s.id, {
            allocation: v.allocation,
            memory: num(v.memory),
            swap: num(v.swap),
            disk: num(v.disk),
            io: num(v.io, 500),
            cpu: num(v.cpu),
            threads: v.threads.trim() || null,
            oom_disabled: v.oom_disabled,
            feature_limits: { databases: num(v.databases), allocations: num(v.allocations), backups: num(v.backups) },
            add_allocations: add,
            remove_allocations: remove,
          });
          setAdd([]);
          setRemove([]);
          invalidate(`admin:node-free:${s.node}`);
          onSaved(n);
          toast('Build configuration saved. Changes apply on the next restart.');
        } catch (err) {
          setError(err);
        } finally {
          setBusy(false);
        }
      }}
    >
      {error && !Object.keys(errors).length ? <ErrorBlock error={error} /> : null}
      <Panel title="Resources">
        <div class="form-grid three">
          <Input label="CPU limit" type="number" min={0} value={v.cpu} onValue={set('cpu')} addon="%" error={errors.cpu} />
          <Input label="CPU pinning" value={v.threads} onValue={set('threads')} mono error={errors.threads} placeholder="0-3" />
          <Input label="Block IO weight" type="number" min={10} max={1000} value={v.io} onValue={set('io')} error={errors.io} />
          <Input label="Memory" type="number" min={0} value={v.memory} onValue={set('memory')} addon="MiB" error={errors.memory} />
          <Input label="Swap" type="number" min={-1} value={v.swap} onValue={set('swap')} addon="MiB" error={errors.swap} />
          <Input label="Disk" type="number" min={0} value={v.disk} onValue={set('disk')} addon="MiB" error={errors.disk} />
        </div>
        <div class="mt-sm">
          <Checkbox checked={v.oom_disabled} onChange={set('oom_disabled')} label="Disable the OOM killer" />
        </div>
      </Panel>
      <div class="grid-2">
        <Panel title="Feature limits">
          <div class="form-grid three">
            <Input label="Databases" type="number" min={0} value={v.databases} onValue={set('databases')} error={errors['feature_limits.databases']} />
            <Input label="Allocations" type="number" min={0} value={v.allocations} onValue={set('allocations')} error={errors['feature_limits.allocations']} />
            <Input label="Backups" type="number" min={0} value={v.backups} onValue={set('backups')} error={errors['feature_limits.backups']} />
          </div>
        </Panel>
        <Panel title="Allocations">
          <div class="stack-sm">
            <Select label="Primary allocation" value={v.allocation ?? ''} onValue={(x) => set('allocation')(Number(x))} error={errors.allocation} options={current.map((a) => ({ value: a.id, label: `${a.alias || a.ip}:${a.port}` }))} />
            <div class="field">
              <span class="label">Assigned</span>
              <div class="pick-list">
                {allocs.map((a) => (
                  <span class="alloc-pill" key={a.id} style={remove.includes(a.id) ? { opacity: 0.5, textDecoration: 'line-through' } : undefined}>
                    {a.alias || a.ip}:{a.port}
                    {a.id !== v.allocation ? (
                      <button type="button" class="btn ghost sm icon" aria-label={remove.includes(a.id) ? 'Keep allocation' : 'Remove allocation'} onClick={() => setRemove((r) => (r.includes(a.id) ? r.filter((x) => x !== a.id) : [...r, a.id]))}>
                        {remove.includes(a.id) ? <RotateCw /> : <Trash2 />}
                      </button>
                    ) : (
                      <span class="badge accent">primary</span>
                    )}
                  </span>
                ))}
              </div>
            </div>
            <AllocationPicker nodeId={s.node} primary={-1} onPrimary={() => {}} extra={add} onExtra={setAdd} hidePrimary />
          </div>
        </Panel>
      </div>
      <div class="row">
        <Button type="submit" variant="primary" class="right" loading={busy}>
          Save build configuration
        </Button>
      </div>
    </form>
  );
}

function Startup({ s, onSaved }: { s: AdminServer; onSaved: (n: AdminServer) => void }) {
  const nests = useNestsWithEggs();
  const [nest, setNest] = useState(s.nest);
  const [eggId, setEggId] = useState(s.egg);
  const [startup, setStartup] = useState(s.container.startup_command);
  const [image, setImage] = useState(s.container.image);
  const [skip, setSkip] = useState(!!s.container.skip_scripts);
  const [env, setEnv] = useState<Record<string, string>>({ ...(s.container.environment || {}) });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const errors = error instanceof ApiError ? error.fields : {};
  const entry = nests.data?.find((n) => n.nest.id === nest);
  const egg = useMemo(() => entry?.eggs.find((e) => e.id === eggId), [entry, eggId]);
  const vars = eggVars(egg);
  const changedEgg = eggId !== s.egg;
  useEffect(() => {
    if (!egg || !changedEgg) return;
    setStartup(egg.startup);
    setImage(Object.values(egg.docker_images || {})[0] || egg.docker_image);
    setEnv(Object.fromEntries(eggVars(egg).map((x) => [x.env_variable, x.default_value ?? ''])));
  }, [egg?.id]);
  if (nests.loading && !nests.data) return <Loading />;
  return (
    <form
      class="stack"
      onSubmit={async (e) => {
        e.preventDefault();
        setBusy(true);
        setError(null);
        try {
          const environment = Object.fromEntries(vars.map((x) => [x.env_variable, env[x.env_variable] ?? '']));
          onSaved(await api.startup(s.id, { startup, environment, egg: eggId, image, skip_scripts: skip }));
          toast(changedEgg ? 'Startup saved. Reinstall the server to apply the new egg.' : 'Startup saved.');
        } catch (err) {
          setError(err);
        } finally {
          setBusy(false);
        }
      }}
    >
      {error && !Object.keys(errors).length ? <ErrorBlock error={error} /> : null}
      <Panel title="Startup command">
        <Textarea value={startup} onValue={setStartup} mono rows={3} error={errors.startup} />
        <p class="faint xs mt-sm">Default for this egg: <span class="mono">{egg?.startup}</span></p>
      </Panel>
      <div class="grid-2">
        <Panel title="Egg">
          <div class="stack-sm">
            <Select label="Nest" value={nest} onValue={(x) => {
              const en = nests.data?.find((n) => n.nest.id === Number(x));
              setNest(Number(x));
              if (en?.eggs[0]) setEggId(en.eggs[0].id);
            }} options={(nests.data || []).map((n) => ({ value: n.nest.id, label: n.nest.name }))} />
            <Select label="Egg" value={eggId} onValue={(x) => setEggId(Number(x))} error={errors.egg} options={(entry?.eggs || []).map((e) => ({ value: e.id, label: e.name }))} />
            {changedEgg ? <Alert kind="warn">Changing the egg resets variables to the new egg's defaults. Reinstall afterwards.</Alert> : null}
            <Checkbox checked={skip} onChange={setSkip} label="Skip the egg install script" />
          </div>
        </Panel>
        <Panel title="Docker image">
          <ImagePicker egg={egg} value={image} onChange={setImage} error={errors.image} />
        </Panel>
      </div>
      <Panel title="Variables">
        <VariableInputs vars={vars} values={env} onChange={(k, x) => setEnv((p) => ({ ...p, [k]: x }))} errors={errors} />
      </Panel>
      <div class="row">
        <Button type="submit" variant="primary" class="right" loading={busy}>
          Save startup
        </Button>
      </div>
    </form>
  );
}

function Databases({ s }: { s: AdminServer }) {
  const { data, error, loading, reload } = useApi(`admin:server-dbs:${s.id}`, () => api.databases(s.id));
  const hosts = useApi('admin:dbhosts', () => dbHostApi.list());
  const [open, setOpen] = useState(false);
  const [db, setDb] = useState('');
  const [remote, setRemote] = useState('%');
  const [host, setHost] = useState('');
  const [del, setDel] = useState<any>(null);
  return (
    <Panel
      flush
      title="Databases"
      sub={`${data?.length ?? 0} of ${s.feature_limits.databases} used`}
      actions={
        <Button size="sm" variant="primary" onClick={() => (setDb(''), setRemote('%'), setHost(String(hosts.data?.items[0]?.id ?? '')), setOpen(true))}>
          <Plus /> New database
        </Button>
      }
    >
      <ErrorBlock error={error} retry={reload} />
      {loading && !data ? (
        <Loading />
      ) : !data?.length ? (
        <Empty title="No databases" />
      ) : (
        <div class="table-wrap">
          <table class="table">
            <thead>
              <tr>
                <th>Database</th>
                <th>Username</th>
                <th>Connections from</th>
                <th>Host</th>
                <th class="shrink" />
              </tr>
            </thead>
            <tbody>
              {data.map((d) => {
                const h = relOne<any>(d, 'host');
                const pw = relOne<any>(d, 'password');
                return (
                  <tr key={d.id}>
                    <td class="mono">{d.database}</td>
                    <td class="mono">
                      {d.username}
                      {pw?.password ? <div style={{ maxWidth: 260 }}><CodeBox text={pw.password} mask /></div> : null}
                    </td>
                    <td class="mono">{d.remote}</td>
                    <td class="mono">{h ? `${h.host}:${h.port}` : `#${d.host}`}</td>
                    <td class="shrink">
                      <div class="actions">
                        <Button
                          size="sm"
                          variant="ghost"
                          icon
                          aria-label="Reset password"
                          title="Reset password"
                          onClick={async () => {
                            try {
                              await api.resetDatabasePassword(s.id, d.id);
                              toast('Password reset.');
                              reload();
                            } catch (e) {
                              toast.error(e);
                            }
                          }}
                        >
                          <KeyRound />
                        </Button>
                        <Button size="sm" variant="ghost" icon aria-label="Delete database" onClick={() => setDel(d)}>
                          <Trash2 />
                        </Button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
      <FormModal
        open={open}
        onClose={() => setOpen(false)}
        title="New database"
        submitLabel="Create"
        onSubmit={async () => {
          await api.createDatabase(s.id, { database: db.trim(), remote: remote.trim() || '%', host: Number(host) });
          reload();
        }}
      >
        <Select label="Database host" value={host} onValue={setHost} options={(hosts.data?.items || []).map((h) => ({ value: h.id, label: `${h.name} (${h.host}:${h.port})` }))} placeholder={hosts.data?.items.length ? undefined : 'No database hosts'} />
        <Input label="Database name" value={db} onValue={setDb} mono required />
        <Input label="Connections from" value={remote} onValue={setRemote} mono />
      </FormModal>
      <ConfirmModal
        open={!!del}
        onClose={() => setDel(null)}
        title="Delete database"
        confirmLabel="Delete"
        onConfirm={async () => {
          await api.deleteDatabase(s.id, del.id);
          reload();
        }}
      >
        <span class="mono">{del?.database}</span> and its data will be deleted.
      </ConfirmModal>
    </Panel>
  );
}

function Mounts({ s }: { s: AdminServer }) {
  const { data, error, loading, reload } = useApi(`admin:mounts:all:full`, () => mountsApi.all({ include: 'eggs,nodes,servers' }));
  const [busy, setBusy] = useState<number | null>(null);
  const usable = (data || []).filter((m) => {
    const eggs = rel(m, 'eggs').map((e: any) => e.id);
    const nodes = rel(m, 'nodes').map((n: any) => n.id);
    return (!eggs.length || eggs.includes(s.egg)) && (!nodes.length || nodes.includes(s.node));
  });
  const attached = (m: Mount) => rel(m, 'servers').some((x: any) => x.id === s.id);
  if (error instanceof ApiError && error.status === 404) return <ErrorBlock error={error} />;
  return (
    <Panel flush title="Mounts" sub="Host directories mounted into this server's container.">
      <ErrorBlock error={error} retry={reload} />
      {loading && !data ? (
        <Loading />
      ) : !usable.length ? (
        <Empty title="No mounts available">Mounts must be linked to this server's egg and node first.</Empty>
      ) : (
        <table class="table">
          <thead>
            <tr>
              <th>Name</th>
              <th>Source</th>
              <th>Target</th>
              <th class="shrink" />
            </tr>
          </thead>
          <tbody>
            {usable.map((m) => (
              <tr key={m.id}>
                <td>
                  <Link href={`/admin/mounts/${m.id}`} class="cell-link">
                    {m.name}
                  </Link>
                  {m.read_only ? <span class="badge" style={{ marginLeft: 6 }}>read only</span> : null}
                </td>
                <td class="mono">{m.source}</td>
                <td class="mono">{m.target}</td>
                <td class="shrink">
                  <Toggle
                    checked={attached(m)}
                    disabled={busy === m.id}
                    label={attached(m) ? 'Mounted' : 'Off'}
                    onChange={async (on) => {
                      setBusy(m.id);
                      try {
                        on ? await api.addMount(s.id, m.id) : await api.removeMount(s.id, m.id);
                        await reload();
                      } catch (e) {
                        toast.error(e);
                      } finally {
                        setBusy(null);
                      }
                    }}
                  />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </Panel>
  );
}

function Manage({ s, reload }: { s: AdminServer; reload: () => void }) {
  const nodes = useNodes();
  const [confirm, setConfirm] = useState<null | 'reinstall' | 'suspend'>(null);
  const [transfer, setTransfer] = useState(false);
  const [target, setTarget] = useState<number | null>(null);
  const [alloc, setAlloc] = useState<number | null>(null);
  const [extra, setExtra] = useState<number[]>([]);
  const others = (nodes.data || []).filter((n) => n.id !== s.node);
  return (
    <div class="grid-2">
      <Panel title="Reinstall">
        <div class="stack-sm">
          <p class="small muted">Runs the egg's install script again. The server is stopped first. Files may be overwritten.</p>
          <div class="row">
            <Button variant="danger" class="right" onClick={() => setConfirm('reinstall')}>
              Reinstall server
            </Button>
          </div>
        </div>
      </Panel>
      <Panel title={s.suspended ? 'Unsuspend' : 'Suspend'}>
        <div class="stack-sm">
          <p class="small muted">{s.suspended ? 'Give the owner access again and allow the server to start.' : 'Stops the server and blocks the owner from using it until unsuspended.'}</p>
          <div class="row">
            {s.suspended ? (
              <Button
                variant="primary"
                class="right"
                onClick={async () => {
                  try {
                    await api.unsuspend(s.id);
                    toast('Server unsuspended.');
                    reload();
                  } catch (e) {
                    toast.error(e);
                  }
                }}
              >
                Unsuspend
              </Button>
            ) : (
              <Button variant="danger" class="right" onClick={() => setConfirm('suspend')}>
                Suspend server
              </Button>
            )}
          </div>
        </div>
      </Panel>
      <Panel title="Transfer">
        <div class="stack-sm">
          <p class="small muted">Move this server to another node. It is archived, sent to the new node and restored there. The server is offline during the transfer.</p>
          <div class="row">
            <Button class="right" disabled={!others.length} onClick={() => (setTarget(others[0]?.id ?? null), setAlloc(null), setExtra([]), setTransfer(true))}>
              Transfer server
            </Button>
          </div>
          {!others.length && nodes.data ? <p class="faint xs">Add another node to transfer servers.</p> : null}
        </div>
      </Panel>
      <ConfirmModal
        open={confirm === 'reinstall'}
        onClose={() => setConfirm(null)}
        title="Reinstall server"
        confirmLabel="Reinstall"
        onConfirm={async () => {
          await api.reinstall(s.id);
          toast('Reinstall started.');
          reload();
        }}
      >
        <strong>{s.name}</strong> will be stopped and reinstalled.
      </ConfirmModal>
      <ConfirmModal
        open={confirm === 'suspend'}
        onClose={() => setConfirm(null)}
        title="Suspend server"
        confirmLabel="Suspend"
        onConfirm={async () => {
          await api.suspend(s.id);
          toast('Server suspended.');
          reload();
        }}
      >
        <strong>{s.name}</strong> will be stopped and its owner locked out.
      </ConfirmModal>
      <FormModal
        open={transfer}
        onClose={() => setTransfer(false)}
        size="wide"
        title="Transfer server"
        submitLabel="Start transfer"
        disabled={!target || !alloc}
        onSubmit={async () => {
          await api.transfer(s.id, { node_id: target!, allocation_id: alloc!, allocation_additional: extra });
          toast('Transfer started.');
          invalidate(`admin:server-transfer:${s.id}`);
          reload();
        }}
      >
        <Select label="Target node" value={target ?? ''} onValue={(x) => (setTarget(Number(x)), setAlloc(null), setExtra([]))} options={others.map((n) => ({ value: n.id, label: `${n.name} (${n.fqdn})` }))} />
        <AllocationPicker nodeId={target} primary={alloc} onPrimary={setAlloc} extra={extra} onExtra={setExtra} />
      </FormModal>
    </div>
  );
}

function Delete({ s }: { s: AdminServer }) {
  const [, navigate] = useLocation();
  const [mode, setMode] = useState<null | 'safe' | 'force'>(null);
  return (
    <div class="grid-2">
      <Panel title="Delete server" class="danger-zone">
        <div class="stack-sm">
          <p class="small muted">Deletes the server from the node and the panel, including its files and databases.</p>
          <div class="row">
            <Button variant="danger" class="right" onClick={() => setMode('safe')}>
              Delete server
            </Button>
          </div>
        </div>
      </Panel>
      <Panel title="Force delete" class="danger-zone">
        <div class="stack-sm">
          <p class="small muted">Removes the server from the panel even if the node cannot be reached. Files may be left on the node.</p>
          <div class="row">
            <Button variant="danger" class="right" onClick={() => setMode('force')}>
              Force delete
            </Button>
          </div>
        </div>
      </Panel>
      <ConfirmModal
        open={!!mode}
        onClose={() => setMode(null)}
        title={mode === 'force' ? 'Force delete server' : 'Delete server'}
        confirmLabel="Delete permanently"
        requireText={s.name}
        onConfirm={async () => {
          await api.destroy(s.id, mode === 'force');
          invalidate('admin:servers');
          toast('Server deleted.');
          navigate('/admin/servers');
        }}
      >
        This cannot be undone.
      </ConfirmModal>
    </div>
  );
}
