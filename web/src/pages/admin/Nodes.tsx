import { useEffect, useMemo, useState } from 'preact/hooks';
import { Link, Route, Switch, useLocation } from 'wouter-preact';
import { Plus, HardDrive, Trash2, RefreshCw, KeyRound } from 'lucide-preact';
import { nodes as api, locations as locApi, apiKeys, Node, AdminAllocation } from '@/api/admin';
import { rel, relOne } from '@/api/fractal';
import { useApi, useTitle, invalidate } from '@/lib/hooks';
import { ApiError, errorMessage } from '@/lib/http';
import { toast } from '@/lib/toast';
import { mb, cls } from '@/lib/format';
import { toYaml } from '@/lib/yaml';
import { Alert, Badge, Button, CodeBox, ConfirmModal, Empty, ErrorBlock, Input, Loading, Meter, PageHead, Pager, Panel, SearchInput, Select, Switch as Toggle, Tabs, Textarea, useForm, CopyButton } from '@/components/ui';
import { useListParams, num } from './common';
import { useNodeHealth, NodeHealthBadge } from './Overview';

export function NodesList() {
  useTitle('Nodes');
  const lp = useListParams();
  const { data, error, loading, reload } = useApi(`admin:nodes:${lp.page}:${lp.q}`, () => api.list({ page: lp.page, search: lp.q || undefined, searchField: 'name', include: 'location,servers' }));
  const health = useNodeHealth(data?.items);
  return (
    <div>
      <PageHead
        title="Nodes"
        sub="Machines running the daemon that host game servers."
        actions={
          <>
            <SearchInput value={lp.query} onValue={lp.setQuery} placeholder="Search nodes" />
            <Link href="/admin/nodes/new" class="btn primary">
              <Plus /> New node
            </Link>
          </>
        }
      />
      <ErrorBlock error={error} retry={reload} />
      <Panel flush>
        {loading && !data ? (
          <Loading />
        ) : !data?.items.length ? (
          <Empty title="No nodes" icon={<HardDrive />}>
            Add a node, then run the daemon on that machine.
          </Empty>
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Status</th>
                  <th class="hide-sm">Location</th>
                  <th>Memory</th>
                  <th class="hide-sm">Disk</th>
                  <th class="num">Servers</th>
                  <th class="shrink hide-sm">SSL</th>
                  <th class="shrink hide-sm">Public</th>
                </tr>
              </thead>
              <tbody>
                {data.items.map((n) => (
                  <tr key={n.id}>
                    <td>
                      <Link href={`/admin/nodes/${n.id}`} class="cell-link">
                        {n.name}
                      </Link>
                      {n.maintenance_mode ? <Badge kind="warn">Maintenance</Badge> : null}
                      <div class="faint xs mono">{n.fqdn}</div>
                    </td>
                    <td>
                      <NodeHealthBadge h={health[n.id]} />
                    </td>
                    <td class="hide-sm">{relOne(n, 'location')?.short ?? `#${n.location_id}`}</td>
                    <td style={{ minWidth: 130 }}>
                      <div class="small tabular">
                        {mb(n.allocated_resources?.memory ?? 0, '0')} / {mb(n.memory)}
                      </div>
                      <Meter value={n.allocated_resources?.memory ?? 0} max={n.memory} />
                    </td>
                    <td class="hide-sm" style={{ minWidth: 130 }}>
                      <div class="small tabular">
                        {mb(n.allocated_resources?.disk ?? 0, '0')} / {mb(n.disk)}
                      </div>
                      <Meter value={n.allocated_resources?.disk ?? 0} max={n.disk} />
                    </td>
                    <td class="num">{rel(n, 'servers').length}</td>
                    <td class="shrink hide-sm">{n.scheme === 'https' ? <Badge kind="ok">HTTPS</Badge> : <Badge>HTTP</Badge>}</td>
                    <td class="shrink hide-sm">{n.public ? 'Yes' : 'No'}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        {data ? <Pager page={data.pagination.current_page} totalPages={data.pagination.total_pages} total={data.pagination.total} onPage={lp.setPage} /> : null}
      </Panel>
    </div>
  );
}

type NodeFormValues = {
  name: string;
  description: string;
  location_id: string;
  fqdn: string;
  scheme: string;
  behind_proxy: boolean;
  public: boolean;
  maintenance_mode: boolean;
  daemon_base: string;
  memory: string;
  memory_overallocate: string;
  disk: string;
  disk_overallocate: string;
  upload_size: string;
  daemon_listen: string;
  tunnel: boolean;
  daemon_local_port: string;
  daemon_sftp: string;
};

function toForm(n?: Node): NodeFormValues {
  return {
    name: n?.name ?? '',
    description: n?.description ?? '',
    location_id: n ? String(n.location_id) : '',
    fqdn: n?.fqdn ?? '',
    scheme: n?.scheme ?? (location.protocol === 'https:' ? 'https' : 'http'),
    behind_proxy: n?.behind_proxy ?? false,
    public: n?.public ?? true,
    maintenance_mode: n?.maintenance_mode ?? false,
    daemon_base: n?.daemon_base ?? '/var/lib/pterodactyl/volumes',
    memory: String(n?.memory ?? ''),
    memory_overallocate: String(n?.memory_overallocate ?? 0),
    disk: String(n?.disk ?? ''),
    disk_overallocate: String(n?.disk_overallocate ?? 0),
    upload_size: String(n?.upload_size ?? 100),
    daemon_listen: String(n?.daemon_listen ?? 8080),
    tunnel: !!n?.behind_proxy && !!n.daemon_local_port,
    daemon_local_port: String(n?.daemon_local_port ?? 8080),
    daemon_sftp: String(n?.daemon_sftp ?? 2022),
  };
}

function fromForm(v: NodeFormValues) {
  return {
    name: v.name.trim(),
    description: v.description.trim() || null,
    location_id: num(v.location_id),
    fqdn: v.fqdn.trim(),
    scheme: v.scheme,
    behind_proxy: v.behind_proxy,
    public: v.public,
    maintenance_mode: v.maintenance_mode,
    daemon_base: v.daemon_base.trim(),
    memory: num(v.memory),
    memory_overallocate: num(v.memory_overallocate),
    disk: num(v.disk),
    disk_overallocate: num(v.disk_overallocate),
    upload_size: num(v.upload_size, 100),
    daemon_listen: num(v.daemon_listen, 8080),
    daemon_local_port: v.tunnel ? num(v.daemon_local_port, 8080) : null,
    daemon_sftp: num(v.daemon_sftp, 2022),
  };
}

function NodeForm({ node, onSaved, submitLabel }: { node?: Node; onSaved: (n: Node) => void; submitLabel: string }) {
  const locs = useApi('admin:locations:all', () => locApi.all());
  const f = useForm<NodeFormValues>(toForm(node));
  useEffect(() => f.setValues(toForm(node)), [node?.id, node?.updated_at]);
  useEffect(() => {
    if (!f.values.location_id && locs.data?.length) f.set('location_id')(String(locs.data[0].id));
  }, [locs.data]);
  const v = f.values;
  const e = f.errors;
  const onSubmit = f.submit(async (vals) => {
    const body = fromForm(vals) as any;
    let saved: Node;
    try {
      saved = node ? await api.update(node.id, body) : await api.create(body);
    } catch (err) {
      // The panel saves the node even when it can't reach the daemon to tell it,
      // so show what is stored now next to that error.
      if (node && !(err instanceof ApiError && err.status === 422)) invalidate('admin:node');
      toast(errorMessage(err), 'danger'); // the form's own message is above the fold here
      throw err;
    }
    invalidate('admin:nodes');
    onSaved(saved);
  });
  // A tunnel hostname only answers on 443, whatever port the daemon uses.
  const setTunnel = (on: boolean) =>
    f.setValues((p) =>
      on
        ? { ...p, tunnel: true, behind_proxy: true, scheme: 'https', daemon_listen: '443', daemon_local_port: p.daemon_listen === '443' ? p.daemon_local_port : p.daemon_listen }
        : { ...p, tunnel: false, daemon_listen: p.daemon_local_port }
    );
  const ipFqdn = /^\d+\.\d+\.\d+\.\d+$/.test(v.fqdn.trim());
  return (
    <form onSubmit={onSubmit} class="stack">
      {f.error && !Object.keys(e).length ? <ErrorBlock error={f.error} /> : null}
      {!locs.loading && !locs.data?.length ? (
        <Alert kind="warn">
          You need a <Link href="/admin/locations">location</Link> before you can add a node.
        </Alert>
      ) : null}
      <div class="grid-2">
        <Panel title="Details">
          <div class="stack-sm">
            <Input label="Name" value={v.name} onValue={f.set('name')} error={e.name} required maxLength={100} />
            <Textarea label="Description" value={v.description} onValue={f.set('description')} error={e.description} rows={2} />
            <Select label="Location" value={v.location_id} onValue={f.set('location_id')} error={e.location_id} options={(locs.data || []).map((l) => ({ value: l.id, label: l.long ? `${l.short} · ${l.long}` : l.short }))} />
            <Toggle checked={v.public} onChange={f.set('public')} label="Public: allow automatic deployment to this node" />
            <Input label="FQDN" value={v.fqdn} onValue={f.set('fqdn')} error={e.fqdn} required mono placeholder="node1.example.com" help="Domain name browsers use to reach the daemon. An IP address only works without SSL." />
            <div>
              <div class="label" style={{ marginBottom: 6 }}>
                Communicate over SSL
              </div>
              <div class="row-wrap">
                <label class="check">
                  <input type="radio" name="scheme" checked={v.scheme === 'https'} onChange={() => f.set('scheme')('https')} /> Use SSL
                </label>
                <label class="check">
                  <input type="radio" name="scheme" checked={v.scheme === 'http'} onChange={() => f.set('scheme')('http')} /> Plain HTTP
                </label>
              </div>
              {location.protocol === 'https:' && v.scheme === 'http' ? <p class="warn xs mt-sm">This panel uses HTTPS, so browsers will block a plain HTTP daemon.</p> : null}
              {ipFqdn && v.scheme === 'https' ? <p class="warn xs mt-sm">SSL certificates cannot be issued for a bare IP address.</p> : null}
            </div>
            <Toggle checked={v.tunnel} onChange={setTunnel} label="Cloudflare Tunnel, or a proxy on the node itself" />
            {v.tunnel ? (
              <p class="faint xs">The panel and browsers connect on port {v.daemon_listen || 443}. The daemon listens on 127.0.0.1:{v.daemon_local_port || 8080}, which is where your tunnel should point.</p>
            ) : (
              <Toggle checked={v.behind_proxy} onChange={f.set('behind_proxy')} label="Behind another proxy (TLS ends at the proxy)" />
            )}
            {node ? <Toggle checked={v.maintenance_mode} onChange={f.set('maintenance_mode')} label="Maintenance mode" /> : null}
          </div>
        </Panel>
        <Panel title="Configuration">
          <div class="stack-sm">
            <Input label="Server file directory" value={v.daemon_base} onValue={f.set('daemon_base')} error={e.daemon_base} mono required />
            <div class="form-grid">
              <Input label="Total memory" type="number" min={0} value={v.memory} onValue={f.set('memory')} error={e.memory} addon="MiB" required />
              <Input label="Memory over-allocation" type="number" min={-1} value={v.memory_overallocate} onValue={f.set('memory_overallocate')} error={e.memory_overallocate} addon="%" help="-1 disables the check." />
              <Input label="Total disk" type="number" min={0} value={v.disk} onValue={f.set('disk')} error={e.disk} addon="MiB" required />
              <Input label="Disk over-allocation" type="number" min={-1} value={v.disk_overallocate} onValue={f.set('disk_overallocate')} error={e.disk_overallocate} addon="%" />
              <Input label={v.tunnel ? 'Public port' : 'Daemon port'} type="number" min={1} max={65535} value={v.daemon_listen} onValue={f.set('daemon_listen')} error={e.daemon_listen} required />
              {v.tunnel ? <Input label="Local daemon port" type="number" min={1} max={65535} value={v.daemon_local_port} onValue={f.set('daemon_local_port')} error={e.daemon_local_port} required /> : null}
              <Input label="SFTP port" type="number" value={v.daemon_sftp} onValue={f.set('daemon_sftp')} error={e.daemon_sftp} required />
              <Input label="Upload limit" type="number" min={1} value={v.upload_size} onValue={f.set('upload_size')} error={e.upload_size} addon="MiB" />
            </div>
            {v.tunnel ? <p class="faint xs">SFTP and game ports don't go through the tunnel, so keep them open on the node.</p> : v.behind_proxy ? <p class="faint xs">Set the daemon port to the one the proxy answers on (for example 443).</p> : null}
          </div>
        </Panel>
      </div>
      <div class="row">
        <Button type="submit" variant="primary" loading={f.busy} class="right">
          {submitLabel}
        </Button>
      </div>
    </form>
  );
}

// A deploy key made right after a node is created, shown once on its
// Configuration tab. Kept in memory only, like the Generate token result.
const freshDeployKeys = new Map<number, string>();

function createDeployKey(node: Node) {
  return apiKeys.create({ memo: `Auto-deploy for node ${node.name}`, description: `Auto-deploy for node ${node.name}`, allowed_ips: [], r_nodes: 3 });
}

export function NodeCreate() {
  useTitle('New node');
  const [, navigate] = useLocation();
  const onSaved = async (n: Node) => {
    try {
      freshDeployKeys.set(n.id, (await createDeployKey(n)).secret);
    } catch {
      /* the Configuration tab still has Generate token */
    }
    navigate(`/admin/nodes/${n.id}/configuration`);
  };
  return (
    <div>
      <PageHead back={{ href: '/admin/nodes', label: 'Nodes' }} title="New node" />
      <NodeForm submitLabel="Create node" onSaved={onSaved} />
    </div>
  );
}

export function NodeView({ id }: { id: number }) {
  const { data: node, error, loading, reload, mutate } = useApi(`admin:node:${id}`, () => api.get(id, 'location,servers'));
  useTitle(node ? `${node.name} · Nodes` : 'Node');
  const [, navigate] = useLocation();
  const [del, setDel] = useState(false);
  if (loading && !node) return <Loading />;
  if (!node) return <ErrorBlock error={error} retry={reload} />;
  const base = `/admin/nodes/${id}`;
  const servers = rel(node, 'servers');
  return (
    <div>
      <PageHead
        back={{ href: '/admin/nodes', label: 'Nodes' }}
        title={node.name}
        sub={<span class="mono">{`${node.scheme}://${node.fqdn}:${node.daemon_listen}`}</span>}
        actions={
          <Button variant="danger" onClick={() => setDel(true)}>
            <Trash2 /> Delete
          </Button>
        }
      />
      <Tabs
        items={[
          { href: base, label: 'About', exact: true },
          { href: `${base}/settings`, label: 'Settings' },
          { href: `${base}/configuration`, label: 'Configuration' },
          { href: `${base}/allocations`, label: 'Allocations' },
          { href: `${base}/servers`, label: `Servers (${servers.length})` },
        ]}
      />
      <Switch>
        <Route path={base}>
          <NodeAbout node={node} />
        </Route>
        <Route path={`${base}/settings`}>
          <NodeForm node={node} submitLabel="Save changes" onSaved={(n) => (mutate((p) => ({ ...p!, ...n })), toast('Node saved.'))} />
        </Route>
        <Route path={`${base}/configuration`}>
          <NodeConfiguration node={node} />
        </Route>
        <Route path={`${base}/allocations`}>
          <NodeAllocations node={node} />
        </Route>
        <Route path={`${base}/servers`}>
          <Panel flush>
            {!servers.length ? (
              <Empty title="No servers on this node" />
            ) : (
              <table class="table">
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>Identifier</th>
                    <th class="num">Memory</th>
                    <th class="num">Disk</th>
                  </tr>
                </thead>
                <tbody>
                  {servers.map((s: any) => (
                    <tr key={s.id}>
                      <td>
                        <Link href={`/admin/servers/${s.id}`} class="cell-link">
                          {s.name}
                        </Link>
                      </td>
                      <td class="mono">{s.identifier}</td>
                      <td class="num">{mb(s.limits?.memory)}</td>
                      <td class="num">{mb(s.limits?.disk)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </Panel>
        </Route>
      </Switch>
      <ConfirmModal
        open={del}
        onClose={() => setDel(false)}
        title="Delete node"
        confirmLabel="Delete node"
        requireText={node.name}
        onConfirm={async () => {
          await api.remove(node.id);
          invalidate('admin:nodes');
          navigate('/admin/nodes');
        }}
      >
        The node must have no servers. Its allocations are deleted too.
      </ConfirmModal>
    </div>
  );
}

function NodeAbout({ node }: { node: Node }) {
  const sys = useApi(`admin:node-system:${node.id}`, () => api.system(node.id), { interval: 30000 });
  const unsupported = sys.error instanceof ApiError && sys.error.status === 404;
  const loc = relOne(node, 'location');
  return (
    <div class="grid-2">
      <Panel title="Daemon" actions={<Button size="sm" variant="ghost" icon aria-label="Refresh" onClick={sys.reload}><RefreshCw /></Button>}>
        {sys.loading && !sys.data ? (
          <Loading />
        ) : unsupported ? (
          <p class="muted small">Live node information is not available from this panel API.</p>
        ) : sys.error || sys.data?.online === false ? (
          <Alert kind="danger" title="Daemon unreachable">
            The panel could not reach the daemon at <span class="mono">{sys.data?.url || `${node.scheme}://${node.fqdn}:${node.daemon_listen}`}</span>.{' '}
            {sys.data?.reason ? <strong>{sys.data.reason}</strong> : 'Check that it is running and the configuration is up to date.'}
            {node.daemon_local_port ? (
              <> Your tunnel should point to <span class="mono">http://127.0.0.1:{node.daemon_local_port}</span> on the node.</>
            ) : node.scheme === 'https' && node.daemon_listen !== 443 ? (
              <>
                {' '}
                If the node uses Cloudflare Tunnel, turn that on in <Link href={`/admin/nodes/${node.id}/settings`}>Settings</Link>: a tunnel only answers on port 443.
              </>
            ) : null}
          </Alert>
        ) : (
          <dl class="kv">
            <dt>Status</dt>
            <dd>
              <Badge kind="ok" dot>
                Online
              </Badge>
            </dd>
            <dt>Daemon version</dt>
            <dd>{sys.data?.version || '—'}</dd>
            <dt>System</dt>
            <dd>{[sys.data?.os, sys.data?.architecture].filter(Boolean).join(' · ') || '—'}</dd>
            <dt>Kernel</dt>
            <dd class="mono">{sys.data?.kernel_version || '—'}</dd>
            <dt>CPU threads</dt>
            <dd>{sys.data?.cpu_count ?? '—'}</dd>
          </dl>
        )}
      </Panel>
      <Panel title="Resources">
        <div class="stack">
          <div>
            <div class="spread small">
              <span>Memory allocated</span>
              <span class="tabular">
                {mb(node.allocated_resources?.memory ?? 0, '0')} of {mb(node.memory)}
              </span>
            </div>
            <Meter value={node.allocated_resources?.memory ?? 0} max={node.memory} />
          </div>
          <div>
            <div class="spread small">
              <span>Disk allocated</span>
              <span class="tabular">
                {mb(node.allocated_resources?.disk ?? 0, '0')} of {mb(node.disk)}
              </span>
            </div>
            <Meter value={node.allocated_resources?.disk ?? 0} max={node.disk} />
          </div>
          <dl class="kv">
            <dt>Location</dt>
            <dd>{loc ? `${loc.short}${loc.long ? ` · ${loc.long}` : ''}` : `#${node.location_id}`}</dd>
            <dt>UUID</dt>
            <dd class="mono">{node.uuid}</dd>
            <dt>SFTP</dt>
            <dd class="mono">
              {node.fqdn}:{node.daemon_sftp}
            </dd>
            {node.description ? (
              <>
                <dt>Description</dt>
                <dd>{node.description}</dd>
              </>
            ) : null}
          </dl>
        </div>
      </Panel>
    </div>
  );
}

function NodeConfiguration({ node }: { node: Node }) {
  const { data, error, loading, reload, mutate } = useApi(`admin:node-config:${node.id}`, () => api.configuration(node.id));
  const yaml = useMemo(() => (data ? toYaml(data) : ''), [data]);
  const [token, setToken] = useState<string | null>(() => {
    const k = freshDeployKeys.get(node.id) ?? null;
    freshDeployKeys.delete(node.id);
    return k;
  });
  const [tokenErr, setTokenErr] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);
  const origin = location.origin;
  // With a local port set, the panel's configuration already has the address.
  // Other proxied nodes keep listening on 127.0.0.1:8080.
  const localPort = node.behind_proxy ? node.daemon_local_port ?? 8080 : null;
  const local = node.behind_proxy && !node.daemon_local_port;
  const configure = token ? `ribbon-wings configure --panel-url ${origin} --token ${token} --node ${node.id}${local ? ' --listen 127.0.0.1:8080' : ''}` : '';
  // The script comes from the GitHub release, not this panel: a CDN bot check in
  // front of the panel would otherwise hand bash an HTML page.
  const install = token ? `curl -fsSL https://github.com/rexsystems/ribbon/releases/latest/download/install.sh | bash -s -- --node --node-id ${node.id} --panel-url ${origin} --token ${token}${local ? ' --local-only' : ''}` : '';

  const generate = async () => {
    setBusy(true);
    setTokenErr(null);
    try {
      setToken((await createDeployKey(node)).secret);
    } catch (e) {
      setTokenErr(e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div class="stack">
      <div class="grid-2" style={{ gridTemplateColumns: 'minmax(0, 3fr) minmax(0, 2fr)' }}>
        <Panel title="Configuration file" sub="/etc/pterodactyl/config.yml on the node" actions={yaml ? <CopyButton text={yaml} label="Copy configuration" /> : null}>
          <ErrorBlock error={error} retry={reload} />
          {loading && !data ? <Loading /> : <pre class="code">{yaml}</pre>}
        </Panel>
        <div class="stack">
          <Panel title="Auto-deploy" sub="Configure the daemon with one command.">
            <div class="stack-sm">
              {token ? (
                <>
                  <div class="field">
                    <span class="label">Install the node</span>
                    <CodeBox text={install} />
                    <span class="help">
                      Run on the node as root (or put sudo in front of bash). Installs Docker and ribbon-wings, writes the configuration and starts the ribbon-wings service. Safe to run again: it keeps an existing configuration.
                      {localPort ? ` The daemon listens on 127.0.0.1:${localPort}: point your tunnel or proxy to http://127.0.0.1:${localPort}.` : ''}
                    </span>
                  </div>
                  <div class="field">
                    <span class="label">Only update the configuration</span>
                    <CodeBox text={configure} />
                    <span class="help">For a machine where ribbon-wings is already installed. Restart it afterwards with systemctl restart ribbon-wings, or install the service with ribbon-wings service install.</span>
                  </div>
                </>
              ) : (
                <p class="small muted">Generate a token to get the commands that install and configure this node. The token is an application API key that can read and write nodes, which the node configuration endpoint needs.</p>
              )}
              {tokenErr ? <ErrorBlock error={tokenErr} /> : null}
              {token ? (
                <Alert kind="ok">Token created. It is only shown in these commands, so copy them now.</Alert>
              ) : (
                <div class="row">
                  <Button variant="primary" class="right" loading={busy} onClick={generate}>
                    <KeyRound /> Generate token
                  </Button>
                </div>
              )}
            </div>
          </Panel>
          <Panel title="Daemon token" class="danger-zone">
            <div class="stack-sm">
              <p class="small muted">Issue a new token if the current one leaked. The daemon stops accepting the panel until its configuration is updated.</p>
              <div class="row">
                <Button variant="danger" class="right" onClick={() => setConfirmReset(true)}>
                  Reset token
                </Button>
              </div>
            </div>
          </Panel>
        </div>
      </div>
      <ConfirmModal
        open={confirmReset}
        onClose={() => setConfirmReset(false)}
        title="Reset daemon token"
        confirmLabel="Reset token"
        onConfirm={async () => {
          const cfg = await api.resetToken(node.id);
          if (cfg && typeof cfg === 'object' && Object.keys(cfg).length) mutate(cfg);
          else reload();
          toast('Daemon token reset. Update the configuration on the node.');
        }}
      >
        The node will reject the panel until you copy the new configuration to it.
      </ConfirmModal>
    </div>
  );
}

function NodeAllocations({ node }: { node: Node }) {
  const [page, setPage] = useState(1);
  const [filter, setFilter] = useState('');
  const { data, error, loading, reload } = useApi(`admin:node-allocs:${node.id}:${page}`, () => api.allocations(node.id, { page, per_page: 100 }));
  const [ip, setIp] = useState('');
  const [alias, setAlias] = useState('');
  const [ports, setPorts] = useState('');
  const [adding, setAdding] = useState(false);
  const [addErr, setAddErr] = useState<unknown>(null);
  const [sel, setSel] = useState<Set<number>>(new Set());
  const [confirmDel, setConfirmDel] = useState<AdminAllocation[] | null>(null);
  const shown = (data?.items || []).filter((a) => !filter || `${a.ip}:${a.port} ${a.alias || ''} ${a.notes || ''}`.includes(filter.trim()));
  const free = shown.filter((a) => !a.assigned);

  const add = async (e: Event) => {
    e.preventDefault();
    setAdding(true);
    setAddErr(null);
    try {
      const list = ports
        .split(/[\s,]+/)
        .map((p) => p.trim())
        .filter(Boolean);
      await api.addAllocations(node.id, { ip: ip.trim(), alias: alias.trim() || null, ports: list });
      setPorts('');
      toast(`Added ${list.join(', ')}.`);
      reload();
    } catch (err) {
      setAddErr(err);
    } finally {
      setAdding(false);
    }
  };

  return (
    <div class="grid-2" style={{ gridTemplateColumns: 'minmax(0, 2fr) minmax(0, 1fr)', alignItems: 'start' }}>
      <Panel
        flush
        title="Allocations"
        sub={data ? `${data.pagination.total} total` : undefined}
        actions={
          <div class="row">
            {sel.size ? (
              <Button size="sm" variant="danger" onClick={() => setConfirmDel((data?.items || []).filter((a) => sel.has(a.id)))}>
                <Trash2 /> Delete {sel.size}
              </Button>
            ) : null}
            <input class="input sm" style={{ width: 160 }} placeholder="Filter" aria-label="Filter allocations" value={filter} onInput={(e) => setFilter((e.target as HTMLInputElement).value)} />
          </div>
        }
      >
        <ErrorBlock error={error} retry={reload} />
        {loading && !data ? (
          <Loading />
        ) : !shown.length ? (
          <Empty title="No allocations">Add IP and port combinations that servers can use.</Empty>
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th class="shrink">
                    <input
                      type="checkbox"
                      aria-label="Select all free allocations"
                      checked={free.length > 0 && free.every((a) => sel.has(a.id))}
                      onChange={(e) => setSel((e.target as HTMLInputElement).checked ? new Set(free.map((a) => a.id)) : new Set())}
                    />
                  </th>
                  <th>IP</th>
                  <th>Alias</th>
                  <th class="num">Port</th>
                  <th>Assigned to</th>
                  <th class="shrink" />
                </tr>
              </thead>
              <tbody>
                {shown.map((a) => {
                  const srv = relOne<any>(a, 'server');
                  return (
                    <tr key={a.id} class={cls(sel.has(a.id) && 'selected')}>
                      <td class="shrink">
                        <input
                          type="checkbox"
                          disabled={a.assigned}
                          aria-label={`Select ${a.ip}:${a.port}`}
                          checked={sel.has(a.id)}
                          onChange={() =>
                            setSel((p) => {
                              const n = new Set(p);
                              n.has(a.id) ? n.delete(a.id) : n.add(a.id);
                              return n;
                            })
                          }
                        />
                      </td>
                      <td class="mono">{a.ip}</td>
                      <td class="mono">{a.alias || <span class="faint">—</span>}</td>
                      <td class="num mono">{a.port}</td>
                      <td>{srv ? <Link href={`/admin/servers/${srv.id}`}>{srv.name}</Link> : a.assigned ? 'Assigned' : <span class="faint">Free</span>}</td>
                      <td class="shrink">
                        {!a.assigned ? (
                          <Button size="sm" variant="ghost" icon aria-label="Delete allocation" onClick={() => setConfirmDel([a])}>
                            <Trash2 />
                          </Button>
                        ) : null}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        {data ? <Pager page={data.pagination.current_page} totalPages={data.pagination.total_pages} onPage={(p) => (setPage(p), setSel(new Set()))} /> : null}
      </Panel>
      <Panel title="Add allocations">
        <form class="stack-sm" onSubmit={add}>
          {addErr ? <ErrorBlock error={addErr} /> : null}
          <Input label="IP address" value={ip} onValue={setIp} mono required placeholder="0.0.0.0" help="The address the daemon binds servers to." />
          <Input label="Alias" value={alias} onValue={setAlias} mono placeholder="play.example.com" help="Optional. Shown to users instead of the IP." />
          <Input label="Ports" value={ports} onValue={setPorts} mono required placeholder="25565, 25570-25580" help="Single ports or ranges, separated by commas or spaces." />
          <div class="row">
            <Button type="submit" variant="primary" class="right" loading={adding}>
              <Plus /> Add
            </Button>
          </div>
        </form>
      </Panel>
      <ConfirmModal
        open={!!confirmDel}
        onClose={() => setConfirmDel(null)}
        title={confirmDel && confirmDel.length > 1 ? `Delete ${confirmDel.length} allocations` : 'Delete allocation'}
        confirmLabel="Delete"
        onConfirm={async () => {
          for (const a of confirmDel!) await api.removeAllocation(node.id, a.id);
          setSel(new Set());
          reload();
        }}
      >
        Only allocations that are not assigned to a server can be deleted.
      </ConfirmModal>
    </div>
  );
}
