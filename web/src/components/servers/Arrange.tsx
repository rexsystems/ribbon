import { ComponentChildren } from 'preact';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import { ChevronRight, FolderPlus, GripVertical, Trash2, X } from 'lucide-preact';
import { listServers, Server } from '@/api/client';
import { ApiError } from '@/lib/http';
import { cls, plural } from '@/lib/format';
import { EASE_OUT, reducedMotion } from '@/lib/motion';
import { Entry, getSavedList, Group, Live, moveGroup, moveServers, removeGroup, REST, saveGroups, Spot, stepServer } from '@/lib/serverlist';
import { toast } from '@/lib/toast';
import { Button, ConfirmModal, ErrorBlock, Select, Switch } from '@/components/ui';
import { ServerItems, ServersView, WithDetails } from './views';

/** Above this the big looks would be a very long way to drag: rows are used instead. */
const MANY = 200;
const MAX_GROUPS = 50;
const newId = () => Array.from(crypto.getRandomValues(new Uint8Array(6)), (b) => b.toString(16).padStart(2, '0')).join('');

/** Saves in the background, one request at a time and always the newest order. */
function useSaving(onConflict: () => void) {
  const [state, setState] = useState<'idle' | 'saving' | 'failed'>('idle');
  const q = useRef({ version: 0, waiting: null as Group[] | null, running: null as Promise<boolean> | null });
  const conflict = useRef(onConflict);
  conflict.current = onConflict;
  const flush = (): Promise<boolean> => {
    const s = q.current;
    if (s.running) return s.running;
    const run = async () => {
      setState('saving');
      while (s.waiting) {
        const groups = s.waiting;
        s.waiting = null;
        try {
          s.version = (await saveGroups(s.version, groups)).version;
        } catch (e) {
          if (e instanceof ApiError && e.status === 409) {
            s.waiting = null;
            toast('Your list was changed somewhere else, so it was loaded again.', 'info');
            conflict.current();
            setState('idle');
            return false;
          }
          s.waiting ??= groups;
          setState('failed');
          toast.error(e);
          return false;
        }
      }
      setState('idle');
      return true;
    };
    s.running = run().finally(() => (s.running = null));
    return s.running;
  };
  useEffect(() => {
    const warn = (e: BeforeUnloadEvent) => {
      if (q.current.waiting || q.current.running) e.preventDefault();
    };
    addEventListener('beforeunload', warn);
    return () => removeEventListener('beforeunload', warn);
  }, []);
  return {
    state,
    flush,
    start: (version: number) => (q.current.version = version),
    save: (groups: Group[]) => {
      q.current.waiting = groups;
      flush();
    },
  };
}

type Held = { kind: 'server'; uuids: Set<string>; label: string } | { kind: 'group'; id: string; label: string };
interface Target {
  spot: Spot;
  /** The line between two servers, from the corner of the list. */
  line?: { left: number; top: number; width: number; height: number };
  /** Into a group that is closed or empty. */
  into?: string;
}
const GAP = 8;

/** How many cards stand next to each other. */
const columns = (rows: HTMLElement[]) => {
  const grid = rows[0]?.closest('.sv-grid');
  return grid ? getComputedStyle(grid).gridTemplateColumns.split(' ').filter((w) => parseFloat(w) > 0).length : 1;
};

/** Every server with all the list shows about it, whatever page or closed group it is in. */
async function everyServer(type?: string): Promise<Map<string, Server>> {
  const out = new Map<string, Server>();
  for (let page = 1; ; page++) {
    const res = await listServers({ type, page, per_page: 100, arrange: 'mine' });
    for (const s of res.items) out.set(s.uuid, s);
    if (page >= res.pagination.total_pages) return out;
  }
}

interface Props {
  type?: string;
  view: ServersView;
  live: Record<string, Live>;
  /** What the search box holds. */
  filter: string;
  shut: string[];
  onShut: (keys: string[]) => void;
  /** Tells which servers are in sight, so their state is asked for. */
  onShown: (identifiers: string[]) => void;
  onDone: (ordered: boolean) => Promise<unknown>;
  /** The list as it was, until everything is here. */
  children: ComponentChildren;
}

/**
 * The server list itself, with handles: every page of it at once, in the look
 * the panel has. Drag servers and groups, pick several and move them together,
 * or use the arrow keys on a handle. Nothing moves until it is dropped, so a
 * finger never loses its server.
 */
export function Arrange({ type, view: look, live, filter, shut, onShut, onShown, onDone, children }: Props) {
  const [groups, setGroups] = useState<Group[] | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [servers, setServers] = useState<Map<string, Server>>(new Map());
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [held, setHeld] = useState<Held | null>(null);
  const [target, setTarget] = useState<Target | null>(null);
  const [removing, setRemoving] = useState<Group | null>(null);
  const [said, setSaid] = useState('');
  const [leaving, setLeaving] = useState(false);
  const list = useRef<HTMLDivElement>(null);
  const ghost = useRef<HTMLDivElement>(null);
  const focus = useRef<string | null>(null);
  /** Servers were put in an order by hand, not only in groups. */
  const ordered = useRef(false);
  const now = useRef<Group[]>([]);
  now.current = groups || [];

  const load = () =>
    Promise.all([getSavedList(type), everyServer(type)]).then(
      ([l, all]) => {
        saving.start(l.version);
        setServers(all);
        setGroups(l.groups);
        setPicked(new Set());
        setError(null);
      },
      (e) => setError(e)
    );
  const saving = useSaving(load);
  useEffect(() => {
    load();
  }, [type]);

  // What moves glides to its new place, so the eye can follow it.
  const was = useRef<Map<string, DOMRect> | null>(null);
  const places = () => {
    if (reducedMotion()) return null;
    const out = new Map<string, DOMRect>();
    for (const el of list.current?.querySelectorAll<HTMLElement>('[data-srv]') ?? []) out.set(el.dataset.srv!, el.getBoundingClientRect());
    return out;
  };
  useLayoutEffect(() => {
    const before = was.current;
    was.current = null;
    if (!before) return;
    const seen = (r: DOMRect) => r.height > 0 && r.bottom > 0 && r.top < innerHeight;
    for (const el of list.current?.querySelectorAll<HTMLElement>('[data-srv]') ?? []) {
      const a = before.get(el.dataset.srv!);
      const b = el.getBoundingClientRect();
      if (!a?.height || (!seen(a) && !seen(b)) || (Math.abs(a.left - b.left) < 1 && Math.abs(a.top - b.top) < 1)) continue;
      el.animate?.([{ transform: `translate(${a.left - b.left}px, ${a.top - b.top}px)` }, { transform: 'none' }], { duration: 240, easing: EASE_OUT });
    }
  }, [groups]);

  const change = (next: Group[]) => {
    if (next === now.current) return;
    now.current = next;
    was.current = places();
    setGroups(next);
    saving.save(next);
  };
  const nameOf = (g: Group) => (g.id === REST ? 'Other servers' : g.name);

  // A handle keeps the focus when its row went to another group.
  useLayoutEffect(() => {
    if (!focus.current) return;
    const el = list.current?.querySelector<HTMLElement>(focus.current);
    focus.current = null;
    if (!el) return;
    el.focus({ preventScroll: true });
    if (el instanceof HTMLInputElement) el.select();
    el.scrollIntoView({ block: 'nearest' });
  }, [groups]);

  // Groups fold while one is dragged: keep it under the pointer, and in sight after.
  const heldTop = useRef(0);
  const heldGroup = held?.kind === 'group' ? held.id : null;
  const wasGroup = useRef<string | null>(null);
  useLayoutEffect(() => {
    const at = (id: string | null) => (id ? list.current?.querySelector(`[data-group="${id}"]`) : null);
    const el = at(heldGroup);
    if (el) scrollBy(0, el.getBoundingClientRect().top - heldTop.current);
    else at(wasGroup.current)?.scrollIntoView({ block: 'nearest' });
    wasGroup.current = heldGroup;
  }, [heldGroup]);

  // ---------- dragging ----------
  const drag = (e: PointerEvent, start: () => Held, grip: boolean) => {
    // A finger on a row scrolls the page; on the handle it drags.
    if (e.button !== 0 || (e.pointerType !== 'mouse' && !grip)) return;
    const from = { x: e.clientX, y: e.clientY };
    const at = { ...from };
    let what: Held | null = null;
    let goal: Target | null = null;
    let frame = 0;
    const find = (): Target | null => {
      const box = list.current?.getBoundingClientRect();
      if (!box || !what) return null;
      const all = [...list.current!.querySelectorAll<HTMLElement>('[data-group]')];
      const across = (y: number, r: DOMRect, spot: Spot): Target => ({ spot, line: { left: r.left - box.left, top: y - box.top - 1.5, width: r.width, height: 3 } });
      if (what.kind === 'group') {
        for (const el of all) {
          const r = el.getBoundingClientRect();
          if (at.y < r.top + r.height / 2) return across(r.top - GAP, r, { group: '', before: el.dataset.group! });
        }
        const end = all.at(-1)?.getBoundingClientRect();
        return end ? across(end.bottom + GAP, end, { group: '', before: null }) : null;
      }
      const g = all.find((el) => at.y < el.getBoundingClientRect().bottom) || all.at(-1);
      if (!g) return null;
      const group = g.dataset.group!;
      const rows = [...g.querySelectorAll<HTMLElement>('[data-srv]')];
      if (!rows.length) return { spot: { group, before: null }, into: group };
      const side = columns(rows) > 1;
      const rects = rows.map((el) => el.getBoundingClientRect());
      const beside = (x: number, r: DOMRect, spot: Spot): Target => ({ spot, line: { left: Math.max(0, Math.min(box.width - 3, x - box.left - 1.5)), top: r.top - box.top, width: 3, height: r.height } });
      for (const [i, r] of rects.entries()) {
        const spot = { group, before: rows[i].dataset.srv! };
        if (!side) {
          if (at.y < r.top + r.height / 2) return across(r.top - (look === 'cards' && i ? GAP : 0), r, spot);
        } else if (at.y < r.top - GAP) {
          // Right of the last card of the row above, or above them all.
          return i ? beside(rects[i - 1].right + GAP, rects[i - 1], spot) : beside(r.left - GAP, r, spot);
        } else if (at.y <= r.bottom + GAP && at.x < r.left + r.width / 2) return beside(r.left - GAP, r, spot);
      }
      // Behind the last one shown, which may not be the last one while searching.
      const end = rects.at(-1)!;
      const inside = now.current.find((x) => x.id === group)?.servers || [];
      const spot = { group, before: inside[inside.findIndex((s) => s.uuid === rows.at(-1)!.dataset.srv) + 1]?.uuid ?? null };
      return side ? beside(end.right + GAP, end, spot) : across(end.bottom + (look === 'cards' ? GAP : 0), end, spot);
    };
    const loop = () => {
      const top = 90 - at.y;
      const bottom = at.y - (innerHeight - 90);
      const by = top > 0 ? -Math.min(18, top / 4) : bottom > 0 ? Math.min(18, bottom / 4) : 0;
      if (by) scrollBy(0, by);
      goal = find();
      setTarget((t) => (JSON.stringify(t) === JSON.stringify(goal) ? t : goal));
      if (ghost.current) ghost.current.style.transform = `translate(${at.x + 14}px, ${at.y - 18}px)`;
      frame = requestAnimationFrame(loop);
    };
    const move = (m: PointerEvent) => {
      if (m.pointerId !== e.pointerId) return;
      at.x = m.clientX;
      at.y = m.clientY;
      if (what || Math.hypot(at.x - from.x, at.y - from.y) < 5) return;
      what = start();
      if (what.kind === 'group') heldTop.current = list.current?.querySelector(`[data-group="${what.id}"]`)?.getBoundingClientRect().top ?? 0;
      setHeld(what);
      frame = requestAnimationFrame(loop);
    };
    const stop = (drop: boolean) => {
      removeEventListener('pointermove', move);
      removeEventListener('pointerup', up);
      removeEventListener('pointercancel', cancel);
      removeEventListener('keydown', key, true);
      cancelAnimationFrame(frame);
      if (!what) return;
      // The click that ends a drag isn't one on the row.
      const swallow = (c: Event) => (c.preventDefault(), c.stopPropagation());
      addEventListener('click', swallow, { capture: true, once: true });
      setTimeout(() => removeEventListener('click', swallow, true), 0);
      setHeld(null);
      setTarget(null);
      const to = drop && find();
      if (!to) return;
      if (what.kind === 'group') {
        focus.current = `[data-grip="${what.id}"]`;
        change(moveGroup(now.current, what.id, to.spot.before));
      } else {
        ordered.current = true;
        change(moveServers(now.current, what.uuids, to.spot));
        setPicked(new Set());
      }
    };
    const up = (m: PointerEvent) => m.pointerId === e.pointerId && ((at.x = m.clientX), (at.y = m.clientY), stop(true));
    const cancel = (m: PointerEvent) => m.pointerId === e.pointerId && stop(false);
    const key = (k: KeyboardEvent) => k.key === 'Escape' && (k.preventDefault(), k.stopPropagation(), stop(false));
    addEventListener('pointermove', move);
    addEventListener('pointerup', up);
    addEventListener('pointercancel', cancel);
    addEventListener('keydown', key, true);
  };
  const holdServer = (s: Entry) => (): Held => {
    const uuids = picked.has(s.uuid) ? picked : new Set([s.uuid]);
    return { kind: 'server', uuids, label: uuids.size > 1 ? plural(uuids.size, 'server') : s.name };
  };

  // ---------- keyboard ----------
  const serverKey = (e: KeyboardEvent, s: Entry) => {
    const g = now.current.find((x) => x.servers.some((y) => y.uuid === s.uuid))!;
    const to = (before: string | null | undefined) => moveServers(now.current, new Set([s.uuid]), { group: g.id, before: before ?? null });
    const at = g.servers.findIndex((y) => y.uuid === s.uuid);
    const last = g.servers.length - 1;
    const wide = columns([(e.currentTarget as HTMLElement).closest<HTMLElement>('[data-srv]')!]);
    const step = { ArrowUp: -wide, ArrowDown: wide, ArrowLeft: wide > 1 ? -1 : 0, ArrowRight: wide > 1 ? 1 : 0 }[e.key];
    const next =
      e.key === 'Home' ? to(g.servers[0].uuid)
      : e.key === 'End' ? to(null)
      : !step ? null
      // Over the edge it goes on in the next group.
      : (step < 0 ? at === 0 : at === last) ? stepServer(now.current, s.uuid, step < 0 ? -1 : 1)
      : step < 0 ? to(g.servers[Math.max(0, at + step)].uuid)
      : to(g.servers[at + step + 1]?.uuid);
    if (!next) return;
    e.preventDefault();
    focus.current = `[data-grip="${s.uuid}"]`;
    ordered.current = true;
    change(next);
    const into = next.find((x) => x.servers.some((y) => y.uuid === s.uuid))!;
    // The handle has to stay in sight.
    if (shut.includes(into.id)) onShut(shut.filter((k) => k !== into.id));
    setSaid(`${s.name}, ${into.servers.findIndex((y) => y.uuid === s.uuid) + 1} of ${into.servers.length} in ${nameOf(into)}`);
  };
  const groupKey = (e: KeyboardEvent, g: Group, i: number) => {
    const all = now.current;
    const next = e.key === 'ArrowUp' && i > 0 ? moveGroup(all, g.id, all[i - 1].id) : e.key === 'ArrowDown' && i < all.length - 1 ? moveGroup(all, g.id, all[i + 2]?.id ?? null) : null;
    if (!next) return;
    e.preventDefault();
    focus.current = `[data-grip="${g.id}"]`;
    change(next);
    setSaid(`${nameOf(g)}, ${next.findIndex((x) => x.id === g.id) + 1} of ${next.length} groups`);
  };

  // ---------- groups and picked servers ----------
  const rename = (g: Group, el: HTMLInputElement) => {
    const name = el.value.trim();
    if (!name) return void (el.value = g.name);
    if (name !== g.name) change(now.current.map((x) => (x.id === g.id ? { ...x, name } : x)));
  };
  const addGroup = (uuids?: Set<string>) => {
    const id = newId();
    const taken = new Set(now.current.map((g) => g.name));
    let name = 'New group';
    for (let n = 2; taken.has(name); n++) name = `New group ${n}`;
    const next = [{ id, name, servers: [] }, ...now.current];
    focus.current = `[data-name="${id}"]`;
    change(uuids ? moveServers(next, uuids, { group: id, before: null }) : next);
    setPicked(new Set());
  };
  const drop = (g: Group) => change(removeGroup(now.current, g.id));
  const toggle = (uuid: string) =>
    setPicked((p) => {
      const n = new Set(p);
      if (!n.delete(uuid)) n.add(uuid);
      return n;
    });
  const moveTo = (id: string) => {
    if (id === '+') return addGroup(picked);
    change(moveServers(now.current, picked, { group: id, before: null }));
    setPicked(new Set());
  };
  const toTop = () => {
    let next = now.current;
    for (const g of now.current) {
      const here = new Set(g.servers.filter((s) => picked.has(s.uuid)).map((s) => s.uuid));
      if (here.size) next = moveServers(next, here, { group: g.id, before: g.servers[0].uuid });
    }
    ordered.current = true;
    change(next);
    setPicked(new Set());
  };
  const done = async () => {
    setLeaving(true);
    if (await saving.flush()) await onDone(ordered.current);
    else setLeaving(false);
  };

  const f = filter.trim().toLowerCase();
  const isOpen = (g: Group) => !!f || !shut.includes(g.id);
  const shown = useMemo(() => (groups || []).map((g) => ({ g, rows: g.servers.filter((s) => servers.has(s.uuid) && (!f || `${s.name} ${s.node} ${s.identifier}`.toLowerCase().includes(f))) })), [groups, servers, f]);
  const visible = shown.filter(({ g }) => isOpen(g)).flatMap(({ rows }) => rows);
  const ids = groups ? visible.map((s) => s.identifier).sort().join(',') : '';
  useEffect(() => {
    if (groups) onShown(ids ? ids.split(',') : []);
  }, [!groups, ids]);
  const view = servers.size > MANY ? 'compact' : look;
  const full = now.current.length > MAX_GROUPS;
  const alone = now.current.length < 2;

  const bar = (
    <div class="srv-bar">
      <span class="arr-hint truncate" role="status">
        {saving.state === 'failed' ? (
          <>
            Not saved. <button type="button" class="linklike arr-retry" onClick={() => saving.flush()}>Try again</button>
          </>
        ) : saving.state === 'saving' ? 'Saving…' : !groups ? error ? '' : 'Loading…' : 'Drag to arrange'}
      </span>
      <Button size="sm" onClick={() => addGroup()} disabled={!groups || full} title={full ? 'There can be at most 50 groups' : undefined}>
        <FolderPlus /> New group
      </Button>
      <Switch checked={!leaving} disabled={leaving} onChange={done} label="Arrange" />
    </div>
  );
  if (!groups) {
    return (
      <>
        {bar}
        <ErrorBlock error={error} retry={load} />
        {children}
      </>
    );
  }

  /** The server as the list draws it, but still: a click picks it, and the handle is beside it. */
  const wrap = (s: Entry, item: ComponentChildren) => (
    <div class={cls('arr-cell', picked.has(s.uuid) && 'picked', held?.kind === 'server' && held.uuids.has(s.uuid) && 'held')} data-srv={s.uuid} key={s.uuid} onPointerDown={(e) => drag(e, holdServer(s), false)} onClick={() => toggle(s.uuid)}>
      <div class="arr-still" inert>
        {item}
      </div>
      <div class="arr-rail">
        <button type="button" class="arr-grip" data-grip={s.uuid} aria-label={`Move ${s.name} with the arrow keys`} title="Drag, or use the arrow keys" onClick={(e) => e.stopPropagation()} onPointerDown={(e) => (e.stopPropagation(), drag(e, holdServer(s), true))} onKeyDown={(e) => serverKey(e, s)}>
          <GripVertical aria-hidden="true" />
        </button>
        <input type="checkbox" aria-label={`Pick ${s.name}`} checked={picked.has(s.uuid)} onClick={(e) => e.stopPropagation()} onChange={() => toggle(s.uuid)} />
      </div>
    </div>
  );

  return (
    <>
      {bar}
      <ErrorBlock error={error} retry={load} />
      <WithDetails on={view === 'details'} items={visible.map((s) => servers.get(s.uuid)!)} live={live}>
        {(details) => (
          <div class={cls('srv-groups arr', `arr-${view}`, held && 'dragging', held?.kind === 'group' && 'folded')} ref={list}>
            {shown.map(({ g, rows }, i) => (
              <section class={cls('srv-group', isOpen(g) && 'open', target?.into === g.id && 'into', held?.kind === 'group' && held.id === g.id && 'held')} data-group={g.id} key={g.id} aria-label={nameOf(g)}>
                {alone ? null : (
                  <div class="arr-head">
                    <button type="button" class="arr-grip" data-grip={g.id} aria-label={`Move the group ${nameOf(g)} with the arrow keys`} title="Drag, or use the arrow keys" onPointerDown={(e) => drag(e, () => ({ kind: 'group', id: g.id, label: nameOf(g) }), true)} onKeyDown={(e) => groupKey(e, g, i)}>
                      <GripVertical aria-hidden="true" />
                    </button>
                    <button type="button" class="arr-fold" aria-expanded={isOpen(g)} aria-label={`${isOpen(g) ? 'Close' : 'Open'} ${nameOf(g)}`} disabled={!!f} onClick={() => onShut(shut.includes(g.id) ? shut.filter((k) => k !== g.id) : [...shut, g.id])}>
                      <ChevronRight aria-hidden="true" />
                    </button>
                    {g.id === REST ? (
                      <span class="arr-name truncate">{nameOf(g)}</span>
                    ) : (
                      <input
                        key={g.name}
                        class="input sm arr-name"
                        data-name={g.id}
                        aria-label="Name of the group"
                        maxLength={60}
                        defaultValue={g.name}
                        onBlur={(e) => rename(g, e.currentTarget)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') e.currentTarget.blur();
                          if (e.key === 'Escape') (e.currentTarget.value = g.name), e.currentTarget.blur();
                        }}
                      />
                    )}
                    <span class="arr-count tabular">{plural(g.servers.length, 'server')}</span>
                    {g.id === REST ? null : (
                      <Button variant="ghost" size="sm" icon aria-label={`Remove the group ${g.name}`} title="Remove the group" onClick={() => (g.servers.length ? setRemoving(g) : drop(g))}>
                        <Trash2 />
                      </Button>
                    )}
                  </div>
                )}
                {isOpen(g) ? (
                  <div class="arr-rows">
                    {rows.length ? (
                      <ServerItems items={rows.map((s) => servers.get(s.uuid)!)} view={view} live={live} few={servers.size <= 4} single={servers.size === 1} details={details} wrap={(s, item) => wrap(s, item)} />
                    ) : (
                      <div class="arr-empty">{f ? 'Nothing here matches' : g.id === REST ? 'Every server is in a group' : 'Drag servers here'}</div>
                    )}
                  </div>
                ) : null}
              </section>
            ))}
            {target?.line ? <div class="arr-line" style={target.line} aria-hidden="true" /> : null}
          </div>
        )}
      </WithDetails>
      {picked.size ? (
        <div class="panel arr-bar" role="group" aria-label="Picked servers">
          <b class="tabular">{picked.size} picked</b>
          <Select aria-label="Move to a group" value="" placeholder="Move to…" onValue={(v) => v && moveTo(v)} options={[...(full ? [] : [{ value: '+', label: 'New group' }]), ...groups.filter(() => !alone).map((g) => ({ value: g.id, label: nameOf(g) }))]} />
          <Button onClick={toTop}>To the top</Button>
          <Button variant="ghost" icon aria-label="Pick none" title="Pick none" onClick={() => setPicked(new Set())}>
            <X />
          </Button>
        </div>
      ) : null}
      {held ? (
        <div class="arr-ghost" ref={ghost} aria-hidden="true">
          {held.label}
        </div>
      ) : null}
      <div class="sr-only" aria-live="assertive">{said}</div>
      <ConfirmModal open={!!removing} onClose={() => setRemoving(null)} title={`Remove the group ${removing?.name}?`} confirmLabel="Remove group" onConfirm={() => drop(removing!)}>
        Only the group goes away. {removing ? plural(removing.servers.length, 'server') : ''} in it will be under Other servers.
      </ConfirmModal>
    </>
  );
}
