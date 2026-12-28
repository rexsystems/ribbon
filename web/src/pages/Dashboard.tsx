import { useEffect, useState } from 'preact/hooks';
import { Link, useSearch, useLocation } from 'wouter-preact';
import { Server as ServerIcon } from 'lucide-preact';
import { listServers, getResources, Server, Resources } from '@/api/client';
import { useApi, useDebounced, useTitle } from '@/lib/hooks';
import { user } from '@/lib/store';
import { bytes, ipPort, mb, pct } from '@/lib/format';
import { Empty, ErrorBlock, Loading, Meter, PageHead, Pager, SearchInput, Switch } from '@/components/ui';
import { ServerStatus } from '@/components/status';

function primaryAddress(s: Server): string {
  const allocs = (s.relationships?.allocations?.data || []).map((d: any) => d.attributes);
  const a = allocs.find((x: any) => x.is_default) || allocs[0];
  return a ? ipPort(a.ip, a.port, a.ip_alias) : '—';
}

function useResources(id: string, enabled: boolean) {
  const [res, setRes] = useState<Resources | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (!enabled) return;
    let alive = true;
    const load = () =>
      getResources(id)
        .then((r) => alive && (setRes(r), setFailed(false)))
        .catch(() => alive && setFailed(true));
    load();
    const t = setInterval(() => document.visibilityState === 'visible' && load(), 20000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [id, enabled]);
  return { res, failed };
}

function ServerRow({ s }: { s: Server }) {
  const blocked = s.is_suspended || s.status === 'suspended' || s.status === 'installing' || s.is_transferring;
  const { res, failed } = useResources(s.identifier, !blocked);
  const r = res?.resources;
  const cpuLimit = s.limits.cpu;
  return (
    <Link href={`/server/${s.identifier}`} class="srv-row">
      <div class="srv-main">
        <div class="srv-name truncate">{s.name}</div>
        <div class="srv-sub truncate">
          <span class="mono">{primaryAddress(s)}</span>
          <span class="faint"> · {s.node}</span>
          {s.description ? <span class="faint hide-sm"> · {s.description}</span> : null}
        </div>
      </div>
      <div class="srv-status">
        <ServerStatus status={s.status} state={failed ? null : res?.current_state ?? (blocked ? null : undefined)} suspended={s.is_suspended} transferring={s.is_transferring} />
      </div>
      <div class="srv-stat">
        <div class="srv-stat-label">CPU</div>
        <div class="tabular">{r ? pct(r.cpu_absolute) : '—'}<span class="faint">{cpuLimit ? ` / ${cpuLimit}%` : ''}</span></div>
        <Meter value={r?.cpu_absolute ?? 0} max={cpuLimit || 100} />
      </div>
      <div class="srv-stat">
        <div class="srv-stat-label">Memory</div>
        <div class="tabular">{r ? bytes(r.memory_bytes) : '—'}<span class="faint"> / {mb(s.limits.memory, '∞')}</span></div>
        <Meter value={r?.memory_bytes ?? 0} max={s.limits.memory * 1024 * 1024} />
      </div>
      <div class="srv-stat hide-sm">
        <div class="srv-stat-label">Disk</div>
        <div class="tabular">{r ? bytes(r.disk_bytes) : '—'}<span class="faint"> / {mb(s.limits.disk, '∞')}</span></div>
        <Meter value={r?.disk_bytes ?? 0} max={s.limits.disk * 1024 * 1024} />
      </div>
    </Link>
  );
}

export default function Dashboard() {
  useTitle('Servers');
  const [, navigate] = useLocation();
  const params = new URLSearchParams(useSearch());
  const page = Math.max(1, Number(params.get('page')) || 1);
  const [all, setAll] = useState(() => localStorage.getItem('rx-show-all') === '1');
  const [query, setQuery] = useState(params.get('q') || '');
  const q = useDebounced(query.trim(), 300);
  const isAdmin = !!user.value?.admin;
  const type = isAdmin && all ? 'admin-all' : undefined;
  const { data, error, loading, reload } = useApi(`servers:${type}:${q}:${page}`, () => listServers({ query: q, page, type, per_page: 50 }));

  const go = (p: number) => navigate(`/?page=${p}${q ? `&q=${encodeURIComponent(q)}` : ''}`);

  return (
    <div class="container">
      <PageHead
        title="Servers"
        sub={type ? 'Showing every server on this panel.' : 'Servers you own or have access to.'}
        actions={
          <>
            <SearchInput value={query} onValue={(v) => setQuery(v)} placeholder="Search servers" />
            {isAdmin ? (
              <Switch
                checked={all}
                onChange={(v) => {
                  setAll(v);
                  localStorage.setItem('rx-show-all', v ? '1' : '0');
                  if (page !== 1) go(1);
                }}
                label="Show all"
              />
            ) : null}
          </>
        }
      />
      <ErrorBlock error={error} retry={reload} />
      {loading && !data ? (
        <Loading label="Loading servers" />
      ) : data && data.items.length === 0 ? (
        <div class="panel">
          <Empty title={q ? 'No servers match your search' : 'No servers yet'} icon={<ServerIcon />}>
            {q ? 'Try a different name, address or identifier.' : 'Servers you own or are invited to appear here.'}
          </Empty>
        </div>
      ) : data ? (
        <div class="panel srv-list">
          {data.items.map((s) => (
            <ServerRow s={s} key={s.uuid} />
          ))}
          <Pager page={data.pagination.current_page} totalPages={data.pagination.total_pages} total={data.pagination.total} onPage={go} />
        </div>
      ) : null}
    </div>
  );
}
