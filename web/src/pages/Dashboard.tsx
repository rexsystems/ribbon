import { ComponentChildren } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import { Link, useSearch, useLocation } from 'wouter-preact';
import { ChevronRight, Server as ServerIcon } from 'lucide-preact';
import { listServers, getResources, Server, ServerOwner, Resources } from '@/api/client';
import { useApi, useDebounced, useTitle } from '@/lib/hooks';
import { user } from '@/lib/store';
import { bytes, cls, initials, ipPort, mb, pct, plural, uptime } from '@/lib/format';
import { Button, CopyText, Empty, ErrorBlock, Meter, PageHead, Pager, SearchInput, Switch } from '@/components/ui';
import { Tween } from '@/lib/motion';
import { notePower, powerStates } from '@/lib/servers';
import { stateKind } from '@/components/status';
import { ServerStatus } from '@/components/status';

const VIEWS = [
  ['list', 'List'],
  ['cards', 'Cards'],
  ['compact', 'Compact'],
  ['live', 'Live'],
] as const;
type View = (typeof VIEWS)[number][0];

function savedView(): View {
  const v = localStorage.getItem('rx-servers-view');
  return VIEWS.find(([id]) => id === v)?.[0] ?? 'list';
}

/** The last samples of each server, for the Live view. Kept while the page is open, whatever the view. */
const SAMPLES = 45;
const history = new Map<string, { cpu: number[]; memory: number[] }>();
function noteSample(id: string, r: Resources['resources']) {
  const h = history.get(id) || { cpu: [], memory: [] };
  history.set(id, { cpu: [...h.cpu, r.cpu_absolute].slice(-SAMPLES), memory: [...h.memory, r.memory_bytes].slice(-SAMPLES) });
}

function primaryAddress(s: Server): string | null {
  const allocs = (s.relationships?.allocations?.data || []).map((d: any) => d.attributes);
  const a = allocs.find((x: any) => x.is_default) || allocs[0];
  return a ? ipPort(a.ip, a.port, a.ip_alias) : null;
}

/**
 * The last answer for each server, when it came, and whether the newest try failed. Another view or
 * an opened group starts from it: asking for 50 servers again on every click would run
 * into the API's limit, and with it the whole panel.
 */
const POLL = 20000;
const latest = new Map<string, { res: Resources | null; at: number; failed: boolean }>();

function useResources(id: string, enabled: boolean) {
  const [state, setState] = useState(() => latest.get(id));
  useEffect(() => {
    if (!enabled) return;
    let alive = true;
    const seen = latest.get(id);
    setState(seen);
    const note = (res: Resources | null) => {
      if (res) {
        noteSample(id, res.resources);
        notePower(id, res.current_state);
      }
      const now = { res: res ?? latest.get(id)?.res ?? null, at: Date.now(), failed: !res };
      latest.set(id, now);
      if (alive) setState(now);
    };
    const load = () => getResources(id).then(note, () => note(null));
    let t: ReturnType<typeof setTimeout>;
    const next = (wait: number) => {
      t = setTimeout(() => {
        if (document.visibilityState === 'visible' || !latest.has(id)) load();
        next(POLL);
      }, wait);
    };
    next(seen ? Math.max(0, seen.at + POLL - Date.now()) : 0);
    return () => {
      alive = false;
      clearTimeout(t);
    };
  }, [id, enabled]);
  return { res: state?.res ?? null, failed: !!state?.failed };
}

/** What every view shows about a server. */
function useServer(s: Server) {
  const blocked = s.is_suspended || s.status === 'suspended' || s.status === 'installing' || s.is_transferring;
  const { res, failed } = useResources(s.identifier, !blocked);
  const kind = blocked ? 'warn' : failed ? undefined : stateKind(res?.current_state);
  return {
    r: res?.resources,
    kind,
    address: primaryAddress(s),
    status: <ServerStatus status={s.status} state={failed ? null : res?.current_state ?? (blocked ? null : undefined)} suspended={s.is_suspended} transferring={s.is_transferring} />,
  };
}

const MB = 1024 * 1024;

function ServerRow({ s }: { s: Server }) {
  const { r, kind, address, status } = useServer(s);
  const cpuLimit = s.limits.cpu;
  return (
    <Link href={`/server/${s.identifier}`} class={cls('srv-row', kind && `is-${kind}`)}>
      <div class="srv-main">
        <div class="srv-name truncate">{s.name}</div>
        <div class="srv-sub truncate">
          {address ? <CopyText text={address} /> : <span class="mono">—</span>}
          <span class="faint"> · {s.node}</span>
          {s.description ? <span class="faint hide-sm"> · {s.description}</span> : null}
        </div>
      </div>
      <div class="srv-status">
        {status}
      </div>
      <div class="srv-stat">
        <div class="srv-stat-label">CPU</div>
        <div class="tabular srv-num">{r ? <Tween value={r.cpu_absolute} format={(n) => pct(n)} /> : '—'}<span class="faint">{cpuLimit ? ` / ${cpuLimit}%` : ''}</span></div>
        <Meter value={r?.cpu_absolute ?? 0} max={cpuLimit || 100} />
      </div>
      <div class="srv-stat">
        <div class="srv-stat-label">Memory</div>
        <div class="tabular srv-num">{r ? <Tween value={r.memory_bytes} format={(n) => bytes(n)} /> : '—'}<span class="faint"> / {mb(s.limits.memory, '∞')}</span></div>
        <Meter value={r?.memory_bytes ?? 0} max={s.limits.memory * 1024 * 1024} />
      </div>
      <div class="srv-stat hide-sm">
        <div class="srv-stat-label">Disk</div>
        <div class="tabular srv-num">{r ? <Tween value={r.disk_bytes} format={(n) => bytes(n)} /> : '—'}<span class="faint"> / {mb(s.limits.disk, '∞')}</span></div>
        <Meter value={r?.disk_bytes ?? 0} max={s.limits.disk * 1024 * 1024} />
      </div>
    </Link>
  );
}

/** A gauge around its number. Without a limit there is nothing to fill, so only the number shows. */
function Ring({ label, value, max, text }: { label: string; value?: number; max: number; text: string }) {
  const p = value !== undefined && max > 0 ? Math.min(100, (value / max) * 100) : 0;
  return (
    <div class="srv-ring">
      <div class="srv-ring-dial">
        <svg viewBox="0 0 64 64" aria-hidden="true">
          <circle cx="32" cy="32" r="28" />
          <circle cx="32" cy="32" r="28" pathLength={100} class={cls('fill', p > 90 ? 'danger' : p > 75 && 'warn')} style={{ strokeDasharray: `${p} 100`, opacity: p > 0.5 ? 1 : 0 }} />
        </svg>
        <b class="tabular">{value === undefined ? '—' : max > 0 ? pct(p, 0) : '∞'}</b>
      </div>
      <span class="srv-stat-label">{label}</span>
      <span class="srv-ring-text tabular">{text}</span>
    </div>
  );
}

function ServerTitle({ s, address, status }: { s: Server; address: string | null; status: ComponentChildren }) {
  return (
    <div class="srv-card-head">
      <div class="srv-main">
        <div class="srv-name truncate">{s.name}</div>
        <div class="srv-sub truncate">{address ? <CopyText text={address} /> : <span class="mono">—</span>}</div>
      </div>
      {status}
    </div>
  );
}

function ServerCard({ s }: { s: Server }) {
  const { r, address, status } = useServer(s);
  return (
    <Link href={`/server/${s.identifier}`} class="panel srv-card">
      <ServerTitle s={s} address={address} status={status} />
      <div class="srv-rings">
        <Ring label="CPU" value={r?.cpu_absolute} max={s.limits.cpu} text={r ? pct(r.cpu_absolute) : '—'} />
        <Ring label="Memory" value={r?.memory_bytes} max={s.limits.memory * MB} text={r ? bytes(r.memory_bytes) : '—'} />
        <Ring label="Disk" value={r?.disk_bytes} max={s.limits.disk * MB} text={r ? bytes(r.disk_bytes) : '—'} />
      </div>
      <div class="srv-card-foot">
        <span class="truncate">{s.node}</span>
        {r?.uptime ? <span class="tabular">up {uptime(r.uptime)}</span> : null}
      </div>
    </Link>
  );
}

function ServerLine({ s }: { s: Server }) {
  const { r, kind, address, status } = useServer(s);
  return (
    <Link href={`/server/${s.identifier}`} class={cls('srv-line', kind && `is-${kind}`)}>
      <span class="srv-name truncate">{s.name}</span>
      <span class="srv-line-address truncate">{address ? <CopyText text={address} /> : <span class="mono">—</span>}</span>
      <span class="srv-line-node truncate">{s.node}</span>
      <span class="srv-line-num tabular" title="CPU">{r ? pct(r.cpu_absolute) : '—'}</span>
      <span class="srv-line-num tabular" title="Memory">{r ? bytes(r.memory_bytes) : '—'}</span>
      <span class="srv-line-num tabular" title="Disk">{r ? bytes(r.disk_bytes) : '—'}</span>
      <span class="srv-line-status">{status}</span>
    </Link>
  );
}

function Spark({ label, values, max, text, limit, color }: { label: string; values: number[]; max: number; text: string; limit: string; color: string }) {
  const W = 200;
  const H = 48;
  const top = max > 0 ? Math.max(max, ...values) : Math.max(1e-9, ...values) * 1.2;
  const pts = values.map((v, i) => `${(W - (values.length - 1 - i) * (W / (SAMPLES - 1))).toFixed(1)},${(H - 1.5 - (Math.max(0, v) / top) * (H - 4)).toFixed(1)}`);
  const first = pts[0]?.split(',')[0];
  return (
    <div class="srv-spark">
      <div class="srv-spark-head">
        <span class="srv-stat-label">{label}</span>
        <span class="srv-num tabular">{text}<span class="faint"> / {limit}</span></span>
      </div>
      <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" aria-hidden="true" style={{ color }}>
        {pts.length > 1 ? (
          <>
            <path d={`M${pts.join('L')}L${W},${H}L${first},${H}Z`} fill="currentColor" opacity="0.13" />
            <path d={`M${pts.join('L')}`} fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" vector-effect="non-scaling-stroke" />
          </>
        ) : null}
      </svg>
    </div>
  );
}

function ServerLive({ s }: { s: Server }) {
  const { r, address, status } = useServer(s);
  const h = history.get(s.identifier);
  return (
    <Link href={`/server/${s.identifier}`} class="panel srv-card">
      <ServerTitle s={s} address={address} status={status} />
      <Spark label="CPU" values={h?.cpu || []} max={s.limits.cpu} text={r ? pct(r.cpu_absolute) : '—'} limit={s.limits.cpu ? `${s.limits.cpu}%` : '∞'} color="var(--accent)" />
      <Spark label="Memory" values={h?.memory || []} max={s.limits.memory * MB} text={r ? bytes(r.memory_bytes) : '—'} limit={mb(s.limits.memory, '∞')} color="var(--chart-2)" />
      <div class="srv-card-foot">
        <span class="truncate">{s.node}</span>
        <span class="tabular">{r ? bytes(r.disk_bytes) : '—'} disk{r?.uptime ? ` · up ${uptime(r.uptime)}` : ''}</span>
      </div>
    </Link>
  );
}

function ServerItems({ items, view, children }: { items: Server[]; view: View; children?: ComponentChildren }) {
  if (view === 'cards' || view === 'live') {
    const Item = view === 'cards' ? ServerCard : ServerLive;
    return (
      <>
        <div class={cls('srv-grid', view === 'live' && 'wide')}>
          {items.map((s) => (
            <Item s={s} key={s.uuid} />
          ))}
        </div>
        {children}
      </>
    );
  }
  const Item = view === 'compact' ? ServerLine : ServerRow;
  return (
    <div class="panel srv-list">
      {view === 'compact' ? (
        <div class="srv-line srv-line-head" aria-hidden="true">
          <span>Server</span>
          <span class="srv-line-address">Address</span>
          <span class="srv-line-node">Node</span>
          <span class="srv-line-num">CPU</span>
          <span class="srv-line-num">Memory</span>
          <span class="srv-line-num">Disk</span>
          <span class="srv-line-status">Status</span>
        </div>
      ) : null}
      {items.map((s) => (
        <Item s={s} key={s.uuid} />
      ))}
      {children}
    </div>
  );
}

// ---------- everyone's servers, by owner ----------
interface Group {
  key: string;
  owner: ServerOwner | null;
  items: Server[];
}

function byOwner(items: Server[]): Group[] {
  const groups = new Map<string, Group>();
  for (const s of items) {
    const owner: ServerOwner | null = s.relationships?.owner?.attributes ?? null;
    const key = owner?.uuid ?? 'unknown';
    if (!groups.has(key)) groups.set(key, { key, owner, items: [] });
    groups.get(key)!.items.push(s);
  }
  return [...groups.values()];
}

function OwnerGroup({ group, open, onToggle, view, cut }: { group: Group; open: boolean; onToggle: () => void; view: View; cut: boolean }) {
  const { owner, items } = group;
  const mine = items[0].server_owner;
  const name = owner?.name || owner?.username || 'Unknown owner';
  // Closed groups aren't asked for their state.
  const running = open ? items.filter((s) => powerStates.value[s.identifier]?.state === 'running').length : null;
  return (
    <section class={cls('srv-group', open && 'open')}>
      <div class="srv-group-head">
        <button type="button" aria-expanded={open} onClick={onToggle}>
          <ChevronRight aria-hidden="true" />
          <span class="avatar" aria-hidden="true">{initials(name)}</span>
          <span class="srv-group-who">
            <span class="srv-group-name truncate">
              {name}
              {mine ? <span class="faint"> (you)</span> : null}
            </span>
            {owner ? <span class="srv-group-mail truncate">{owner.name ? `${owner.username} · ${owner.email}` : owner.email}</span> : null}
          </span>
          <span class="srv-group-count tabular">
            {running !== null ? `${running} of ${items.length} running` : plural(items.length, 'server')}
            {cut ? ' on this page' : ''}
          </span>
        </button>
        {owner ? <Link href={`/admin/users/${owner.id}`} class="srv-group-link">View user</Link> : null}
      </div>
      {open ? <ServerItems items={items} view={view} /> : null}
    </section>
  );
}

function savedClosed(): string[] {
  try {
    const v = JSON.parse(localStorage.getItem('rx-owners-closed') || '[]');
    return Array.isArray(v) ? v : [];
  } catch {
    return [];
  }
}

export default function Dashboard() {
  useTitle('Servers');
  const [, navigate] = useLocation();
  const params = new URLSearchParams(useSearch());
  const page = Math.max(1, Number(params.get('page')) || 1);
  const [all, setAll] = useState(() => localStorage.getItem('rx-show-all') === '1');
  const [view, setView] = useState(savedView);
  const [closed, setClosed] = useState(savedClosed);
  const [closedIn, setClosedIn] = useState<{ q: string; keys: string[] }>({ q: '', keys: [] });
  const [query, setQuery] = useState(params.get('q') || '');
  const q = useDebounced(query.trim(), 300);
  const isAdmin = !!user.value?.admin;
  const type = isAdmin && all ? 'admin-all' : undefined;
  const { data, error, loading, reload } = useApi(`servers:${type}:${q}:${page}`, () => listServers({ query: q, page, type, per_page: 50, include: type && 'owner' }));

  const groups = type && data ? byOwner(data.items) : null;
  // A search shows what it found, also in groups you closed. What you close then only counts for that search.
  const shut = q ? (closedIn.q === q ? closedIn.keys : []) : closed;
  const isOpen = (g: Group) => !shut.includes(g.key);
  const allOpen = !groups || groups.every(isOpen);
  const close = (keys: string[]) => {
    if (q) return setClosedIn({ q, keys });
    setClosed(keys);
    localStorage.setItem('rx-owners-closed', JSON.stringify(keys));
  };
  /** Collapse all and Expand all: owners on other pages stay as they are. */
  const closeAll = (yes: boolean) => {
    const here = (groups || []).map((g) => g.key);
    close([...shut.filter((k) => !here.includes(k)), ...(yes ? here : [])]);
  };

  const running = (data?.items || []).filter((s) => powerStates.value[s.identifier]?.state === 'running').length;
  const go = (p: number) => navigate(`/?page=${p}${q ? `&q=${encodeURIComponent(q)}` : ''}`);

  const pager = data ? <Pager page={data.pagination.current_page} totalPages={data.pagination.total_pages} total={data.pagination.total} onPage={go} /> : null;

  return (
    <div class="container">
      <PageHead
        title="Servers"
        sub={
          <>
            {type ? 'Every server on this panel.' : 'Servers you own or have access to.'}
            {data?.items.length ? (
              <span class="head-stat">
                {allOpen ? (
                  <>
                    <span class={cls('dot', running ? 'ok' : undefined)} aria-hidden="true" />
                    <span class="tabular">{running}</span> of <span class="tabular">{data.items.length}</span> running
                  </>
                ) : (
                  <span class="tabular">{plural(data.pagination.total, 'server')}</span>
                )}
              </span>
            ) : null}
          </>
        }
        actions={
          <>
            <div class="segments srv-views" role="radiogroup" aria-label="How servers are shown">
              {VIEWS.map(([id, label]) => (
                <button
                  key={id}
                  type="button"
                  role="radio"
                  aria-checked={view === id}
                  onClick={() => {
                    setView(id);
                    localStorage.setItem('rx-servers-view', id);
                  }}
                >
                  {label}
                </button>
              ))}
            </div>
            <SearchInput
              value={query}
              onValue={(v) => {
                setQuery(v);
                // What it finds starts on the first page.
                if (page !== 1) navigate('/');
              }}
              placeholder={type ? 'Search servers or owners' : 'Search servers'}
            />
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
        <div class="panel srv-list" aria-busy="true" aria-label="Loading servers">
          {[0, 1, 2, 3].map((i) => (
            <div class="srv-row skeleton-srv" key={i}>
              <div>
                <div class="skeleton" style={{ height: 16, width: `${46 - i * 6}%` }} />
                <div class="skeleton mt-sm" style={{ height: 12, width: '62%' }} />
              </div>
              <div class="skeleton" style={{ height: 22, width: 80 }} />
              {[0, 1, 2].map((j) => (
                <div class="srv-stat" key={j}>
                  <div class="skeleton" style={{ height: 12, width: '40%' }} />
                  <div class="skeleton" style={{ height: 5 }} />
                </div>
              ))}
            </div>
          ))}
        </div>
      ) : data && data.items.length === 0 ? (
        <div class="panel">
          <Empty title={q ? 'No servers match your search' : 'No servers yet'} icon={<ServerIcon />}>
            {q ? 'Try a different name, address or identifier.' : 'Servers you own or are invited to appear here.'}
          </Empty>
        </div>
      ) : data ? (
        groups ? (
          <div class="srv-groups">
            {groups.length > 1 && !q ? (
              <div class="srv-groups-bar">
                <span class="faint">Grouped by owner</span>
                <Button size="sm" variant="ghost" onClick={() => closeAll(allOpen)}>
                  {allOpen ? 'Collapse all' : 'Expand all'}
                </Button>
              </div>
            ) : null}
            {groups.map((g, i) => (
              <OwnerGroup
                key={g.key}
                group={g}
                view={view}
                open={isOpen(g)}
                onToggle={() => close(isOpen(g) ? [...shut, g.key] : shut.filter((k) => k !== g.key))}
                cut={(i === 0 && page > 1) || (i === groups.length - 1 && page < data.pagination.total_pages)}
              />
            ))}
            {pager}
          </div>
        ) : (
          <ServerItems items={data.items} view={view}>{pager}</ServerItems>
        )
      ) : null}
    </div>
  );
}
