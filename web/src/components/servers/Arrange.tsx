import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import { FolderPlus, GripVertical, Trash2, X } from 'lucide-preact';
import { ApiError } from '@/lib/http';
import { cls, plural } from '@/lib/format';
import { Entry, getSavedList, Group, moveGroup, moveServers, removeGroup, REST, saveGroups, Spot, stepServer } from '@/lib/serverlist';
import { toast } from '@/lib/toast';
import { Button, ConfirmModal, ErrorBlock, Loading, PageHead, SearchInput, Select } from '@/components/ui';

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
  /** Where the line is drawn, from the top of the list. */
  top: number;
  spot: Spot;
}

/**
 * Everything on one page, whatever the list's pages are: drag servers and
 * groups, pick several and move them together, or use the arrow keys on a
 * handle. Nothing moves until it is dropped, so a finger never loses its row.
 */
export function Arrange({ type, onDone }: { type?: string; onDone: (ordered: boolean) => void }) {
  const [groups, setGroups] = useState<Group[] | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [filter, setFilter] = useState('');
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
    getSavedList(type).then(
      (l) => {
        saving.start(l.version);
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

  const change = (next: Group[]) => {
    if (next === now.current) return;
    now.current = next;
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
      const line = (y: number, spot: Spot) => ({ top: y - box.top, spot });
      if (what.kind === 'group') {
        for (const el of all) {
          const r = el.getBoundingClientRect();
          if (at.y < r.top + r.height / 2) return line(r.top - 7, { group: '', before: el.dataset.group! });
        }
        const end = all.at(-1)?.getBoundingClientRect();
        return end ? line(end.bottom + 5, { group: '', before: null }) : null;
      }
      const g = all.find((el) => at.y < el.getBoundingClientRect().bottom) || all.at(-1);
      if (!g) return null;
      const group = g.dataset.group!;
      const rows = [...g.querySelectorAll<HTMLElement>('[data-srv]')];
      for (const el of rows) {
        const r = el.getBoundingClientRect();
        if (at.y < r.top + r.height / 2) return line(r.top, { group, before: el.dataset.srv! });
      }
      const end = (rows.at(-1) || g.querySelector('.arr-empty') || g).getBoundingClientRect();
      if (!rows.length) return line(end.top + end.height / 2, { group, before: null });
      // Behind the last one shown, which may not be the last one while filtering.
      const servers = now.current.find((x) => x.id === group)?.servers || [];
      const i = servers.findIndex((s) => s.uuid === rows.at(-1)!.dataset.srv);
      return line(end.bottom, { group, before: servers[i + 1]?.uuid ?? null });
    };
    const loop = () => {
      const top = 90 - at.y;
      const bottom = at.y - (innerHeight - 90);
      const by = top > 0 ? -Math.min(18, top / 4) : bottom > 0 ? Math.min(18, bottom / 4) : 0;
      if (by) scrollBy(0, by);
      goal = find();
      setTarget((t) => (t?.top === goal?.top ? t : goal));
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
    const one = new Set([s.uuid]);
    const next =
      e.key === 'ArrowUp' ? stepServer(now.current, s.uuid, -1)
      : e.key === 'ArrowDown' ? stepServer(now.current, s.uuid, 1)
      : e.key === 'Home' ? moveServers(now.current, one, { group: g.id, before: g.servers[0].uuid })
      : e.key === 'End' ? moveServers(now.current, one, { group: g.id, before: null })
      : null;
    if (!next) return;
    e.preventDefault();
    focus.current = `[data-grip="${s.uuid}"]`;
    ordered.current = true;
    change(next);
    const to = next.find((x) => x.servers.some((y) => y.uuid === s.uuid))!;
    setSaid(`${s.name}, ${to.servers.findIndex((y) => y.uuid === s.uuid) + 1} of ${to.servers.length} in ${nameOf(to)}`);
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
    setFilter('');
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
    if (await saving.flush()) onDone(ordered.current);
    else setLeaving(false);
  };

  const f = filter.trim().toLowerCase();
  const shown = useMemo(() => (groups || []).map((g) => ({ g, rows: f ? g.servers.filter((s) => `${s.name} ${s.node} ${s.identifier}`.toLowerCase().includes(f)) : g.servers })), [groups, f]);
  const full = now.current.length > MAX_GROUPS;
  const alone = now.current.length < 2;

  return (
    <div class="container narrow">
      <PageHead
        title="Arrange servers"
        sub={
          <span role="status">
            {saving.state === 'failed' ? (
              <>
                The last change isn’t saved. <button type="button" class="linklike arr-retry" onClick={() => saving.flush()}>Try again</button>
              </>
            ) : saving.state === 'saving' ? 'Saving…' : 'Drag servers where you want them. Only you see this order.'}
          </span>
        }
        actions={
          <>
            <Button onClick={() => addGroup()} disabled={!groups || full} title={full ? 'There can be at most 50 groups' : undefined}>
              <FolderPlus /> New group
            </Button>
            <Button variant="primary" onClick={done} loading={leaving}>
              Done
            </Button>
          </>
        }
      />
      <ErrorBlock error={error} retry={load} />
      {!groups ? error ? null : <Loading /> : (
        <>
          {groups.reduce((n, g) => n + g.servers.length, 0) > 8 ? <SearchInput value={filter} onValue={setFilter} placeholder="Find a server" class="arr-find" /> : null}
          <div class={cls('arr', held && 'dragging', held?.kind === 'group' && 'folded')} ref={list}>
            {shown.map(({ g, rows }, i) => (
              <section class={cls('panel arr-group', held?.kind === 'group' && held.id === g.id && 'held')} data-group={g.id} key={g.id} aria-label={nameOf(g)}>
                {alone ? null : (
                  <div class="arr-head">
                    <button type="button" class="arr-grip" data-grip={g.id} aria-label={`Move the group ${nameOf(g)} with the arrow keys`} title="Drag, or use the arrow keys" onPointerDown={(e) => drag(e, () => ({ kind: 'group', id: g.id, label: nameOf(g) }), true)} onKeyDown={(e) => groupKey(e, g, i)}>
                      <GripVertical aria-hidden="true" />
                    </button>
                    {g.id === REST ? (
                      <span class="arr-name">{nameOf(g)}</span>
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
                <div class="arr-rows">
                  {rows.map((s) => (
                    <div class={cls('arr-row', picked.has(s.uuid) && 'picked', held?.kind === 'server' && held.uuids.has(s.uuid) && 'held')} data-srv={s.uuid} key={s.uuid} onPointerDown={(e) => drag(e, holdServer(s), false)}>
                      <button type="button" class="arr-grip" data-grip={s.uuid} aria-label={`Move ${s.name} with the arrow keys`} title="Drag, or use the arrow keys" onPointerDown={(e) => (e.stopPropagation(), drag(e, holdServer(s), true))} onKeyDown={(e) => serverKey(e, s)}>
                        <GripVertical aria-hidden="true" />
                      </button>
                      <label class="arr-pick">
                        <input type="checkbox" checked={picked.has(s.uuid)} onChange={() => toggle(s.uuid)} />
                        <span class="srv-name truncate">{s.name}</span>
                        <span class="arr-node truncate">{s.node}</span>
                      </label>
                    </div>
                  ))}
                  {rows.length ? null : <div class="arr-empty">{f ? 'Nothing here matches' : g.id === REST ? 'Every server is in a group' : 'Drag servers here'}</div>}
                </div>
              </section>
            ))}
            {target ? <div class="arr-line" style={{ top: target.top }} aria-hidden="true" /> : null}
          </div>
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
        </>
      )}
      {held ? (
        <div class="arr-ghost" ref={ghost} aria-hidden="true">
          {held.label}
        </div>
      ) : null}
      <div class="sr-only" aria-live="assertive">{said}</div>
      <ConfirmModal open={!!removing} onClose={() => setRemoving(null)} title={`Remove the group ${removing?.name}?`} confirmLabel="Remove group" onConfirm={() => drop(removing!)}>
        Only the group goes away. {removing ? plural(removing.servers.length, 'server') : ''} in it will be under Other servers.
      </ConfirmModal>
    </div>
  );
}
