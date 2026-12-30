import { ComponentChildren } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { Link, useSearch, useLocation } from 'wouter-preact';
import { ArrowDownUp, ChevronRight, Server as ServerIcon } from 'lucide-preact';
import { listServers, Server, ServerOwner } from '@/api/client';
import { Paginated } from '@/api/fractal';
import { invalidate, useApi, useDebounced, useTitle } from '@/lib/hooks';
import { user } from '@/lib/store';
import { bytes, cls, initials, mb, pct, plural } from '@/lib/format';
import { Arrangement, Live, movingSort, REST, saveSort, Sort, SORTS, useLive } from '@/lib/serverlist';
import { loadServerIndex } from '@/lib/servers';
import { toast } from '@/lib/toast';
import { Button, CopyText, Empty, ErrorBlock, Meter, PageHead, Pager, SearchInput, Select, Switch } from '@/components/ui';
import { primaryAddress } from '@/components/CommandPalette';
import { stateKind } from '@/components/status';
import { Arrange } from '@/components/servers/Arrange';
import { isOn, ServerCard, Status, Sub, Summary, Tile } from '@/components/servers/cards';
import { Tween } from '@/lib/motion';

const VIEWS = [
  ['cards', 'Cards'],
  ['list', 'List'],
  ['compact', 'Compact'],
] as const;
type View = (typeof VIEWS)[number][0];

function savedView(): View {
  const v = localStorage.getItem('rx-servers-look');
  return VIEWS.find(([id]) => id === v)?.[0] ?? 'cards';
}

const MB = 1024 * 1024;
const kindOf = (s: Server, live?: Live) => (s.is_suspended || s.status || s.is_transferring ? 'warn' : stateKind(live?.state));

function ServerRow({ s, live }: { s: Server; live?: Live }) {
  const kind = kindOf(s, live);
  const r = isOn(live) ? live : undefined;
  return (
    <Link href={`/server/${s.identifier}`} class={cls('srv-row', kind && `is-${kind}`)}>
      <div class="sv-head">
        <Tile s={s} live={live} />
        <div class="srv-main">
          <div class="srv-name truncate">{s.name}</div>
          <Sub s={s} live={live}>
            {r?.players ? <span>{plural(r.players.online, 'player')}</span> : null}
          </Sub>
        </div>
      </div>
      <div class="srv-status">
        <Status s={s} live={live} />
      </div>
      <div class="srv-stat">
        <div class="srv-stat-label">CPU</div>
        <div class="tabular srv-num">{r ? <Tween value={r.cpu} format={(n) => pct(n)} /> : '—'}<span class="faint">{s.limits.cpu ? ` / ${s.limits.cpu}%` : ''}</span></div>
        <Meter value={r?.cpu ?? 0} max={s.limits.cpu || 100} />
      </div>
      <div class="srv-stat">
        <div class="srv-stat-label">Memory</div>
        <div class="tabular srv-num">{r ? <Tween value={r.memory} format={(n) => bytes(n)} /> : '—'}<span class="faint"> / {mb(s.limits.memory, '∞')}</span></div>
        <Meter value={r?.memory ?? 0} max={s.limits.memory * MB} />
      </div>
      <div class="srv-stat hide-sm">
        <div class="srv-stat-label">Disk</div>
        <div class="tabular srv-num">{live?.state ? <Tween value={live.disk} format={(n) => bytes(n)} /> : '—'}<span class="faint"> / {mb(s.limits.disk, '∞')}</span></div>
        <Meter value={live?.disk ?? 0} max={s.limits.disk * MB} />
      </div>
    </Link>
  );
}

function ServerLine({ s, live }: { s: Server; live?: Live }) {
  const kind = kindOf(s, live);
  const address = primaryAddress(s);
  const r = isOn(live) ? live : undefined;
  return (
    <Link href={`/server/${s.identifier}`} class={cls('srv-line', kind && `is-${kind}`)}>
      <span class="srv-name truncate">{s.name}</span>
      <span class="srv-line-address truncate">{address ? <CopyText text={address} /> : <span class="mono">—</span>}</span>
      <span class="srv-line-node truncate">{s.node}</span>
      <span class="srv-line-num tabular" title="CPU">{r ? pct(r.cpu) : '—'}</span>
      <span class="srv-line-num tabular" title="Memory">{r ? bytes(r.memory) : '—'}</span>
      <span class="srv-line-num tabular" title="Disk">{live?.state ? bytes(live.disk) : '—'}</span>
      <span class="srv-line-status"><Status s={s} live={live} /></span>
    </Link>
  );
}

function ServerItems({ items, view, live, few, single }: { items: Server[]; view: View; live: Record<string, Live>; few: boolean; single: boolean }) {
  if (view === 'cards') {
    return (
      <div class={cls('sv-grid', few && 'few', single && 'single')}>
        {items.map((s) => (
          <ServerCard s={s} live={live[s.identifier]} key={s.uuid} />
        ))}
      </div>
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
        <Item s={s} live={live[s.identifier]} key={s.uuid} />
      ))}
    </div>
  );
}

function Waiting({ view }: { view: View }) {
  const cards = view === 'cards';
  return (
    <div class={cards ? 'sv-grid' : 'panel srv-list'} aria-busy="true" aria-label="Loading servers">
      {[0, 1, 2].map((i) => (
        <div class={cards ? 'panel sv-card' : 'srv-row skeleton-srv'} key={i}>
          <div class={cards ? 'sv-card-in' : undefined}>
            <div class="skeleton" style={{ height: 18, width: `${46 - i * 6}%` }} />
            <div class={cls('skeleton', !cards && 'mt-sm')} style={{ height: cards ? 100 : 12, width: cards ? '100%' : '62%' }} />
          </div>
        </div>
      ))}
    </div>
  );
}

// ---------- groups: somebody's own, or everyone's servers by owner ----------
interface Section {
  id: string;
  name: string;
  /** Under the name. */
  sub?: string;
  link?: { href: string; label: string };
  avatar?: boolean;
  items: Server[];
  /** In the whole group, also on other pages; missing when that isn't known. */
  total?: number;
  /** Goes on over the edge of this page. */
  cut?: boolean;
}

function byOwner(items: Server[], page: number, pages: number): Section[] {
  const out = new Map<string, Section>();
  for (const s of items) {
    const o: ServerOwner | null = s.relationships?.owner?.attributes ?? null;
    const id = o?.uuid ?? 'unknown';
    let g = out.get(id);
    if (!g) {
      const name = o?.name || o?.username || 'Unknown owner';
      g = {
        id,
        name: s.server_owner ? `${name} (you)` : name,
        sub: o ? (o.name ? `${o.username} · ${o.email}` : o.email) : undefined,
        link: o ? { href: `/admin/users/${o.id}`, label: 'View user' } : undefined,
        avatar: true,
        items: [],
      };
      out.set(id, g);
    }
    g.items.push(s);
  }
  const list = [...out.values()];
  if (list.length && page > 1) list[0].cut = true;
  if (list.length && page < pages) list.at(-1)!.cut = true;
  return list;
}

function byGroup(items: Server[], a: Arrangement): Section[] {
  const at = new Map(items.map((s) => [s.uuid, s]));
  return a.sections.map((g) => ({
    id: g.id,
    name: g.id === REST ? 'Other servers' : g.name,
    items: g.servers.flatMap((u) => at.get(u) ?? []),
    total: g.total,
    cut: g.servers.length > 0 && g.servers.length < g.total,
  }));
}

function GroupSection({ g, open, onToggle, live, children }: { g: Section; open: boolean; onToggle: () => void; live: Record<string, Live>; children: ComponentChildren }) {
  const count = g.total ?? g.items.length;
  // Closed groups aren't asked for their state.
  const known = open ? g.items.map((s) => live[s.identifier]).filter(Boolean) : [];
  const on = known.filter(isOn);
  const players = on.reduce((n, l) => n + (l.players?.online || 0), 0);
  return (
    <section class={cls('srv-group', open && 'open')}>
      <div class="srv-group-head">
        <button type="button" aria-expanded={open} onClick={onToggle}>
          <ChevronRight aria-hidden="true" />
          {g.avatar ? <span class="avatar" aria-hidden="true">{initials(g.name)}</span> : null}
          <span class="srv-group-who">
            <span class="srv-group-name truncate">{g.name}</span>
            {g.sub ? <span class="srv-group-mail truncate">{g.sub}</span> : null}
          </span>
          <span class="srv-group-count tabular">
            {!open || !known.length ? plural(count, 'server') : g.cut && g.total ? `${g.items.length} of ${g.total} servers on this page` : `${on.length} of ${count} running${g.cut ? ' on this page' : ''}`}
            {players ? <span class="hide-sm"> · {plural(players, 'player')}</span> : null}
          </span>
        </button>
        {g.link ? <Link href={g.link.href} class="srv-group-link">{g.link.label}</Link> : null}
      </div>
      {open ? children : null}
    </section>
  );
}

function savedList(key: string): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(key) || '[]');
    return Array.isArray(v) ? v.filter((x) => typeof x === 'string') : [];
  } catch {
    return [];
  }
}
const CLOSED = { mine: 'rx-groups-closed', owner: 'rx-owners-closed' };

export default function Dashboard() {
  const [arranging, setArranging] = useState(false);
  useTitle(arranging ? 'Arrange servers' : 'Servers');
  const [, navigate] = useLocation();
  const params = new URLSearchParams(useSearch());
  const page = Math.max(1, Number(params.get('page')) || 1);
  const [all, setAll] = useState(() => localStorage.getItem('rx-show-all') === '1');
  const [view, setView] = useState(savedView);
  const [grouping, setGrouping] = useState<'owner' | 'mine'>(() => (localStorage.getItem('rx-all-group') === 'mine' ? 'mine' : 'owner'));
  const [sort, setSort] = useState<Sort | null>(null);
  const [closed, setClosed] = useState(() => ({ mine: savedList(CLOSED.mine), owner: savedList(CLOSED.owner) }));
  const [closedIn, setClosedIn] = useState<{ q: string; keys: string[] }>({ q: '', keys: [] });
  const [query, setQuery] = useState(params.get('q') || '');
  const q = useDebounced(query.trim(), 300);
  const isAdmin = !!user.value?.admin;
  const type = isAdmin && all ? 'admin-all' : undefined;
  const by = type ? grouping : 'mine';

  // A search shows what it found, also in groups you closed. What you close then only counts for that search.
  const shut = q ? (closedIn.q === q ? closedIn.keys : []) : closed[by];
  const close = (keys: string[]) => {
    if (q) return setClosedIn({ q, keys });
    setClosed({ ...closed, [by]: keys });
    localStorage.setItem(CLOSED[by], JSON.stringify(keys));
  };
  const kept = useRef<{ key: string; data: Paginated<Server> } | null>(null);
  // Servers in your own closed groups take no place on the page, so the panel has to know them.
  const without = by === 'mine' ? shut.join(',') : '';
  const { data, error, loading, reload } = useApi(
    arranging ? null : `servers:${type}:${by}:${q}:${page}:${sort}:${without}`,
    () => listServers({ query: q, page, type, per_page: 50, include: type && by === 'owner' ? 'owner' : undefined, arrange: sort ?? 'saved', closed: without }),
    { interval: movingSort(sort ?? kept.current?.data.meta.arrangement?.sort) ? 60_000 : undefined }
  );
  // Another page, order or closed group: the old one stays until the new one is here.
  const key = `${type}:${by}`;
  useEffect(() => {
    if (data) kept.current = { key, data };
  }, [data, key]);
  const list = data ?? (loading && kept.current?.key === key ? kept.current.data : undefined);

  const a = list?.meta.arrangement as Arrangement | undefined;
  const sections = !list ? [] : by === 'owner' ? byOwner(list.items, list.pagination.current_page, list.pagination.total_pages) : a ? byGroup(list.items, a) : [];
  // One group of everything needs no name above it.
  const grouped = by === 'owner' || (!!a && a.groups > 0 && sections.some((g) => g.id !== REST));
  const isOpen = (g: Section) => !shut.includes(g.id);
  const { live, total } = useLive(list ? (grouped ? sections.filter(isOpen).flatMap((g) => g.items) : list.items).map((s) => s.identifier) : null, type);
  const allOpen = sections.every(isOpen);
  /** Collapse all and Expand all: groups on other pages stay as they are. */
  const closeAll = (yes: boolean) => {
    const here = sections.map((g) => g.id);
    close([...shut.filter((k) => !here.includes(k)), ...(yes ? here : [])]);
  };

  const go = (p: number) => navigate(`/?page=${p}${q ? `&q=${encodeURIComponent(q)}` : ''}`);
  const toggle = (g: Section) => {
    if (!isOpen(g)) return close(shut.filter((k) => k !== g.id));
    close([...shut, g.id]);
    // One that began on an earlier page has its name there.
    if (by === 'mine' && page > 1 && g.cut && g === sections[0]) go(page - 1);
  };

  const count = a?.total ?? list?.pagination.total ?? 0;
  const first = () => page !== 1 && go(1);
  const pickSort = (s: Sort) => {
    setSort(s);
    first();
    saveSort(s).catch(toast.error);
  };

  if (arranging) {
    return (
      <Arrange
        type={type}
        onDone={(ordered) => {
          if (ordered && (sort ?? a?.sort) !== 'mine') pickSort('mine');
          setArranging(false);
          first();
          kept.current = null;
          invalidate('servers:');
          loadServerIndex(true);
        }}
      />
    );
  }

  const few = count <= 4;
  return (
    <div class="container">
      <PageHead
        title="Servers"
        sub={type ? 'Every server on this panel.' : 'Servers you own or have access to.'}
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
                    localStorage.setItem('rx-servers-look', id);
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
              placeholder={by === 'owner' ? 'Search servers or owners' : 'Search servers'}
            />
            {isAdmin ? (
              <Switch
                checked={all}
                onChange={(v) => {
                  setAll(v);
                  localStorage.setItem('rx-show-all', v ? '1' : '0');
                  first();
                }}
                label="Show all"
              />
            ) : null}
          </>
        }
      />
      <ErrorBlock error={error} retry={reload} />
      {total && total.servers > 1 && !q ? <Summary total={total} /> : null}
      {list && !q && count > 1 ? (
        <div class="srv-bar">
          <Select size="sm" aria-label="Sort by" value={sort ?? a?.sort ?? 'mine'} onValue={(v) => pickSort(v as Sort)} options={SORTS.map(([value, label]) => ({ value, label }))} />
          {type ? (
            <Select
              size="sm"
              aria-label="Group by"
              value={by}
              onValue={(v) => {
                setGrouping(v as 'owner' | 'mine');
                localStorage.setItem('rx-all-group', v);
                first();
              }}
              options={[{ value: 'owner', label: 'By owner' }, { value: 'mine', label: 'My groups' }]}
            />
          ) : null}
          <span class="grow" />
          {grouped && sections.length > 1 ? (
            <Button size="sm" variant="ghost" onClick={() => closeAll(allOpen)}>
              {allOpen ? 'Collapse all' : 'Expand all'}
            </Button>
          ) : null}
          <Button
            size="sm"
            onClick={() => {
              // Your groups are what you arrange, also when Show all was sorted by owner.
              if (type && by === 'owner') {
                setGrouping('mine');
                localStorage.setItem('rx-all-group', 'mine');
              }
              setArranging(true);
            }}
          >
            <ArrowDownUp /> Arrange
          </Button>
        </div>
      ) : null}
      {!list ? (
        loading ? <Waiting view={view} /> : null
      ) : !list.items.length && !sections.length ? (
        <div class="panel">
          <Empty title={q ? 'No servers match your search' : 'No servers yet'} icon={<ServerIcon />}>
            {q ? 'Try a different name, address or identifier.' : 'Servers you own or are invited to appear here.'}
          </Empty>
        </div>
      ) : (
        <div class="srv-groups">
          {grouped
            ? sections.map((g) => (
                <GroupSection key={g.id} g={g} live={live} open={isOpen(g)} onToggle={() => toggle(g)}>
                  <ServerItems items={g.items} view={view} live={live} few={few} single={count === 1} />
                </GroupSection>
              ))
            : <ServerItems items={list.items} view={view} live={live} few={few} single={count === 1} />}
          <Pager page={list.pagination.current_page} totalPages={list.pagination.total_pages} total={list.pagination.total_pages > 1 ? list.pagination.total : undefined} onPage={go} />
        </div>
      )}
    </div>
  );
}
