import { useEffect, useState } from 'preact/hooks';
import { Link } from 'wouter-preact';
import { overview, nodes as nodesApi, Node, NodeSystem } from '@/api/admin';
import { useApi, useTitle } from '@/lib/hooks';
import { config } from '@/lib/store';
import { ApiError } from '@/lib/http';
import { mb } from '@/lib/format';
import { Badge, Empty, ErrorBlock, Loading, Meter, PageHead, Panel } from '@/components/ui';
import { UpdateBanner } from './Updates';

export function useNodeHealth(list: Node[] | undefined) {
  const [health, setHealth] = useState<Record<number, NodeSystem | 'error' | 'unsupported' | undefined>>({});
  useEffect(() => {
    if (!list) return;
    let alive = true;
    for (const n of list) {
      nodesApi
        .system(n.id)
        .then((s) => alive && setHealth((h) => ({ ...h, [n.id]: s })))
        .catch((e) => alive && setHealth((h) => ({ ...h, [n.id]: e instanceof ApiError && e.status === 404 ? 'unsupported' : 'error' })));
    }
    return () => {
      alive = false;
    };
  }, [list?.map((n) => n.id).join(',')]);
  return health;
}

export function NodeHealthBadge({ h }: { h: NodeSystem | 'error' | 'unsupported' | undefined }) {
  if (h === undefined) return <Badge>Checking</Badge>;
  if (h === 'unsupported') return <Badge>Unknown</Badge>;
  if (h === 'error' || h.online === false) return <span title={h !== 'error' ? h.reason : undefined}><Badge kind="danger" dot>Offline</Badge></span>;
  return (
    <Badge kind="ok" dot>
      Online{h.version ? ` · ${h.version}` : ''}
    </Badge>
  );
}

export default function Overview() {
  useTitle('Admin overview');
  const ov = useApi('admin:overview', overview);
  const nodeList = useApi('admin:nodes:all', () => nodesApi.all());
  const health = useNodeHealth(nodeList.data);
  const notAvailable = ov.error instanceof ApiError && ov.error.status === 404;
  const c = ov.data?.counts;
  const stats: [string, number | undefined, string][] = [
    ['Servers', c?.servers, '/admin/servers'],
    ['Users', c?.users, '/admin/users'],
    ['Nodes', c?.nodes ?? nodeList.data?.length, '/admin/nodes'],
    ['Locations', c?.locations, '/admin/locations'],
    ['Nests', c?.nests, '/admin/nests'],
    ['Eggs', c?.eggs, '/admin/nests'],
  ];
  return (
    <div>
      <PageHead title="Overview" sub={`${config.value.name}${ov.data?.version || config.value.version ? ` · version ${ov.data?.version || config.value.version}` : ''}`} />
      {ov.error && !notAvailable ? <ErrorBlock error={ov.error} retry={ov.reload} /> : null}
      <UpdateBanner />
      <div class="stat-grid">
        {stats.map(([label, v, href]) => (
          <Link href={href} class="panel stat-card" key={label} style={{ color: 'inherit' }}>
            <div class="l">{label}</div>
            <div class="v">{v ?? '—'}</div>
          </Link>
        ))}
      </div>
      <div class="section-title">Nodes</div>
      <Panel flush>
        {nodeList.loading && !nodeList.data ? (
          <Loading />
        ) : nodeList.error ? (
          <div class="panel-body">
            <ErrorBlock error={nodeList.error} retry={nodeList.reload} />
          </div>
        ) : !nodeList.data?.length ? (
          <Empty title="No nodes yet">
            <Link href="/admin/nodes/new">Add your first node</Link> to start hosting servers.
          </Empty>
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Node</th>
                  <th>Status</th>
                  <th class="hide-sm">System</th>
                  <th>Memory allocated</th>
                  <th class="hide-sm">Disk allocated</th>
                </tr>
              </thead>
              <tbody>
                {nodeList.data.map((n) => {
                  const h = health[n.id];
                  const sys = h && typeof h === 'object' ? h : null;
                  return (
                    <tr key={n.id}>
                      <td>
                        <Link href={`/admin/nodes/${n.id}`} class="cell-link">
                          {n.name}
                        </Link>
                        <div class="faint xs mono">{n.fqdn}</div>
                      </td>
                      <td>
                        <NodeHealthBadge h={h} />
                      </td>
                      <td class="hide-sm faint small">{sys ? [sys.os, sys.architecture, sys.cpu_count ? `${sys.cpu_count} CPU` : null].filter(Boolean).join(' · ') : '—'}</td>
                      <td style={{ minWidth: 160 }}>
                        <div class="small tabular">
                          {mb(n.allocated_resources?.memory ?? 0, '0')} / {mb(n.memory)}
                        </div>
                        <Meter value={n.allocated_resources?.memory ?? 0} max={n.memory * (1 + Math.max(0, n.memory_overallocate) / 100)} />
                      </td>
                      <td class="hide-sm" style={{ minWidth: 160 }}>
                        <div class="small tabular">
                          {mb(n.allocated_resources?.disk ?? 0, '0')} / {mb(n.disk)}
                        </div>
                        <Meter value={n.allocated_resources?.disk ?? 0} max={n.disk * (1 + Math.max(0, n.disk_overallocate) / 100)} />
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </Panel>
    </div>
  );
}
