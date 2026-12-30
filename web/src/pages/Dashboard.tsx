import { ComponentChildren } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { Link, useSearch, useLocation } from 'wouter-preact';
import { ChevronRight, Server as ServerIcon } from 'lucide-preact';
import { listServers, Server, ServerOwner } from '@/api/client';
import { Paginated } from '@/api/fractal';
import { invalidate, useApi, useDebounced, useTitle } from '@/lib/hooks';
import { look } from '@/lib/look';
import { user } from '@/lib/store';
import { bytes, cls, plural } from '@/lib/format';
import { Arrangement, Live, movingSort, REST, saveSort, Sort, SORTS, useLive } from '@/lib/serverlist';
import { loadServerIndex } from '@/lib/servers';
import { toast } from '@/lib/toast';
import { Button, Empty, ErrorBlock, PageHead, Pager, SearchInput, Select, Switch } from '@/components/ui';
import { Avatar } from '@/components/Avatar';
import { Arrange } from '@/components/servers/Arrange';
import { isOn, Summary } from '@/components/servers/cards';
import { ServerItems, ServersView, Waiting, WithDetails } from '@/components/servers/views';

// ---------- groups: somebody's own, or everyone's servers by owner ----------
interface Section {
  id: string;
  name: string;
  /** Under the name. */
  sub?: string;
  link?: { href: string; label: string };
  owner?: { name: string; email?: string };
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
        owner: { name, email: o?.email },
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
          {g.owner ? <Avatar name={g.owner.name} email={g.owner.email} /> : null}
          <span class="srv-group-who">
            <span class="srv-group-name truncate">{g.name}</span>
            {g.sub ? <span class="srv-group-mail truncate">{g.sub}</span> : null}
          </span>
          <span class="srv-group-count tabular">
            {!open || !known.length ? plural(count, 'server') : g.cut && g.total ? `${g.items.length} of ${g.total} servers on this page` : `${on.length} of ${count} running${g.cut ? ' on this page' : ''}`}
            {players ? <span class="hide-sm"> · {plural(players, 'player')}</span> : null}
            {on.length > 1 ? <span class="hide-sm"> · {bytes(on.reduce((n, l) => n + l.memory, 0))}</span> : null}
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
  /** While arranging: the servers in sight, on every page of the list. */
  const [arranged, setArranged] = useState<string[] | null>(null);
  useTitle('Servers');
  const [, navigate] = useLocation();
  const params = new URLSearchParams(useSearch());
  const page = Math.max(1, Number(params.get('page')) || 1);
  const [all, setAll] = useState(() => localStorage.getItem('rx-show-all') === '1');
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
  const keepClosed = (which: 'mine' | 'owner', keys: string[]) => {
    setClosed({ ...closed, [which]: keys });
    localStorage.setItem(CLOSED[which], JSON.stringify(keys));
  };
  const close = (keys: string[]) => (q ? setClosedIn({ q, keys }) : keepClosed(by, keys));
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
  const list = data ?? (!error && kept.current?.key === key ? kept.current.data : undefined);

  const a = list?.meta.arrangement as Arrangement | undefined;
  const sections = !list ? [] : by === 'owner' ? byOwner(list.items, list.pagination.current_page, list.pagination.total_pages) : a ? byGroup(list.items, a) : [];
  // One group of everything needs no name above it.
  const grouped = by === 'owner' || (!!a && a.groups > 0 && sections.some((g) => g.id !== REST));
  const isOpen = (g: Section) => !shut.includes(g.id);
  const shown = grouped ? sections.filter(isOpen).flatMap((g) => g.items) : list?.items ?? [];
  const { live, total } = useLive(arranging && arranged ? arranged : list ? shown.map((s) => s.identifier) : null, type);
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

  const arrange = (on: boolean) => {
    // Your groups are what you arrange, also when Show all was sorted by owner.
    if (on && type && by === 'owner') {
      setGrouping('mine');
      localStorage.setItem('rx-all-group', 'mine');
    }
    setArranged(null);
    setArranging(on);
  };
  const arrangeDone = async (ordered: boolean) => {
    // The new order is there before the handles go, so nothing jumps.
    const next = await listServers({ query: q, page: 1, type, per_page: 50, arrange: ordered ? 'mine' : sort ?? 'saved', closed: without }).catch(() => null);
    kept.current = next && { key, data: next };
    if (ordered && (sort ?? a?.sort) !== 'mine') pickSort('mine');
    first();
    invalidate('servers:');
    loadServerIndex(true);
    arrange(false);
  };

  // Picked by the admin in the theme studio, for everyone.
  const view: ServersView = look.value.servers;
  const shownSort = sort ?? a?.sort;
  const few = count <= 4;
  const body = !list ? (
    loading || arranging ? <Waiting view={view} /> : null
  ) : !list.items.length && !sections.length ? (
      <div class="panel">
        <Empty title={q ? 'No servers match your search' : 'No servers yet'} icon={<ServerIcon />}>
          {q ? 'Try a different name, address or identifier.' : 'Servers you own or are invited to appear here.'}
        </Empty>
      </div>
  ) : (
      <WithDetails on={view === 'details'} items={shown} live={live}>
        {(details) => (
          <div class="srv-groups">
            {grouped
              ? sections.map((g) => (
                  <GroupSection key={g.id} g={g} live={live} open={isOpen(g)} onToggle={() => toggle(g)}>
                    <ServerItems items={g.items} view={view} live={live} few={few} single={count === 1} sort={shownSort} details={details} />
                  </GroupSection>
                ))
              : <ServerItems items={list.items} view={view} live={live} few={few} single={count === 1} sort={shownSort} details={details} />}
            <Pager page={list.pagination.current_page} totalPages={list.pagination.total_pages} total={list.pagination.total_pages > 1 ? list.pagination.total : undefined} onPage={go} />
          </div>
        )}
      </WithDetails>
  );
  return (
    <div class="container">
      <PageHead
        title="Servers"
        sub={type ? 'Every server on this panel.' : 'Servers you own or have access to.'}
        actions={
          <>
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
                disabled={arranging}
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
      {look.value.serverStats && total && total.servers > 1 && !q ? <Summary total={total} /> : null}
      {arranging ? (
        <Arrange type={type} view={view} live={live} filter={query} shut={closed.mine} onShut={(keys) => keepClosed('mine', keys)} onShown={setArranged} onDone={arrangeDone}>
          {body}
        </Arrange>
      ) : null}
      {!arranging && list && !q && count > 1 ? (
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
          <Switch checked={false} onChange={() => arrange(true)} label="Arrange" />
        </div>
      ) : null}
      {arranging ? null : body}
    </div>
  );
}
