import { Link } from 'wouter-preact';
import { Plus, Server } from 'lucide-preact';
import { servers as api } from '@/api/admin';
import { relOne } from '@/api/fractal';
import { useApi, useTitle } from '@/lib/hooks';
import { mb } from '@/lib/format';
import { Badge, Empty, ErrorBlock, Loading, PageHead, Pager, Panel, SearchInput } from '@/components/ui';
import { useListParams } from './common';

export function adminStatus(s: { suspended: boolean; status: string | null; container?: { installed: number } }) {
  if (s.suspended) return <Badge kind="danger">Suspended</Badge>;
  if (s.status === 'installing') return <Badge kind="warn" dot>Installing</Badge>;
  if (s.status === 'install_failed' || s.status === 'reinstall_failed') return <Badge kind="danger">Install failed</Badge>;
  if (s.status === 'restoring_backup') return <Badge kind="warn">Restoring</Badge>;
  if (s.status) return <Badge>{s.status}</Badge>;
  return <Badge kind="ok">Active</Badge>;
}

export function ServersList() {
  useTitle('Servers');
  const lp = useListParams();
  const { data, error, loading, reload } = useApi(`admin:servers:${lp.page}:${lp.q}`, () => api.list({ page: lp.page, search: lp.q || undefined, searchField: 'name', include: 'user,node,allocations' }));
  return (
    <div>
      <PageHead
        title="Servers"
        sub="Every server on this panel."
        actions={
          <>
            <SearchInput value={lp.query} onValue={lp.setQuery} placeholder="Search by name" />
            <Link href="/admin/servers/new" class="btn primary">
              <Plus /> New server
            </Link>
          </>
        }
      />
      <ErrorBlock error={error} retry={reload} />
      <Panel flush>
        {loading && !data ? (
          <Loading />
        ) : !data?.items.length ? (
          <Empty title={lp.q ? 'No servers match' : 'No servers'} icon={<Server />} />
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Owner</th>
                  <th class="hide-sm">Node</th>
                  <th class="hide-sm">Address</th>
                  <th class="num hide-sm">Memory</th>
                  <th class="shrink">Status</th>
                </tr>
              </thead>
              <tbody>
                {data.items.map((s) => {
                  const owner = relOne<any>(s, 'user');
                  const node = relOne<any>(s, 'node');
                  const alloc = (s.relationships?.allocations?.data || []).map((d: any) => d.attributes).find((a: any) => a.id === s.allocation);
                  return (
                    <tr key={s.id}>
                      <td>
                        <Link href={`/admin/servers/${s.id}`} class="cell-link">
                          {s.name}
                        </Link>
                        <div class="faint xs mono">{s.identifier}</div>
                      </td>
                      <td>{owner ? <Link href={`/admin/users/${owner.id}`}>{owner.username}</Link> : `#${s.user}`}</td>
                      <td class="hide-sm">{node ? <Link href={`/admin/nodes/${node.id}`}>{node.name}</Link> : `#${s.node}`}</td>
                      <td class="hide-sm mono small">{alloc ? `${alloc.alias || alloc.ip}:${alloc.port}` : '—'}</td>
                      <td class="num hide-sm">{mb(s.limits.memory)}</td>
                      <td class="shrink">{adminStatus(s)}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        {data ? <Pager page={data.pagination.current_page} totalPages={data.pagination.total_pages} total={data.pagination.total} onPage={lp.setPage} /> : null}
      </Panel>
    </div>
  );
}
