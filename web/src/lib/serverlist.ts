import { useEffect, useState } from 'preact/hooks';
import { http } from './http';
import { notePower } from './servers';

// Ribbon's own server list: the saved order and groups, and what the cards show.

export const SORTS = [
  ['mine', 'My order'],
  ['name', 'Name'],
  ['running', 'Running first'],
  ['cpu', 'CPU use'],
  ['memory', 'Memory use'],
  ['disk', 'Disk use'],
  ['newest', 'Newest first'],
] as const;
export type Sort = (typeof SORTS)[number][0];
/** These change while you look, so the list is asked for again now and then. */
export const movingSort = (s?: string) => s === 'running' || s === 'cpu' || s === 'memory' || s === 'disk';

/** The id of the group that holds every server not put in another one. */
export const REST = 'rest';

/** `meta.arrangement` of the list. */
export interface Arrangement {
  sort: Sort;
  /** All servers, also those in closed groups. */
  total: number;
  /** How many groups this person made. */
  groups: number;
  /** The groups on this page; `servers` are the uuids shown here. */
  sections: { id: string; name: string; total: number; servers: string[] }[];
}

// ---------- arranging ----------
export interface Entry {
  uuid: string;
  identifier: string;
  name: string;
  node: string;
}
export interface Group {
  id: string;
  name: string;
  servers: Entry[];
}
export interface SavedList {
  version: number;
  sort: Sort;
  groups: Group[];
}
export const getSavedList = (type?: string) => http.get<SavedList>('/api/client/server-list', { type });
export const saveGroups = (version: number, groups: Group[]) =>
  http.put<{ version: number }>('/api/client/server-list', { version, groups: groups.map((g) => ({ id: g.id, name: g.name, servers: g.servers.map((s) => s.uuid) })) });
export const saveSort = (sort: Sort) => http.put('/api/client/server-list', { sort });

/** Where something goes: in front of `before`, or at the end of the group. */
export interface Spot {
  group: string;
  before: string | null;
}

/** Moves servers next to each other, in the order they had. */
export function moveServers(groups: Group[], uuids: Set<string>, to: Spot): Group[] {
  const moving = groups.flatMap((g) => g.servers.filter((s) => uuids.has(s.uuid)));
  // The one it should go in front of may be moving too: take the next that stays.
  const target = groups.find((g) => g.id === to.group);
  if (!target || !moving.length) return groups;
  let at = to.before === null ? -1 : target.servers.findIndex((s) => s.uuid === to.before);
  while (at >= 0 && at < target.servers.length && uuids.has(target.servers[at].uuid)) at++;
  const before = at >= 0 ? target.servers[at]?.uuid : undefined;
  return groups.map((g) => {
    const left = g.servers.filter((s) => !uuids.has(s.uuid));
    if (g.id !== to.group) return left.length === g.servers.length ? g : { ...g, servers: left };
    const i = before === undefined ? left.length : left.findIndex((s) => s.uuid === before);
    return { ...g, servers: [...left.slice(0, i), ...moving, ...left.slice(i)] };
  });
}

/** `before` is a group's id, null for the end. */
export function moveGroup(groups: Group[], id: string, before: string | null): Group[] {
  const g = groups.find((x) => x.id === id);
  if (!g || before === id) return groups;
  const left = groups.filter((x) => x.id !== id);
  const i = before === null ? left.length : left.findIndex((x) => x.id === before);
  return [...left.slice(0, i), g, ...left.slice(i)];
}

/** One step with the keyboard, into the next group at the edges. */
export function stepServer(groups: Group[], uuid: string, by: 1 | -1): Group[] {
  const gi = groups.findIndex((g) => g.servers.some((s) => s.uuid === uuid));
  if (gi < 0) return groups;
  const list = groups[gi].servers;
  const i = list.findIndex((s) => s.uuid === uuid);
  const one = new Set([uuid]);
  if (i + by >= 0 && i + by < list.length) return moveServers(groups, one, { group: groups[gi].id, before: (by < 0 ? list[i - 1] : list[i + 2])?.uuid ?? null });
  const next = groups[gi + by];
  return next ? moveServers(groups, one, { group: next.id, before: by < 0 ? null : next.servers[0]?.uuid ?? null }) : groups;
}

/** The servers of a removed group go first among the ones without a group. */
export function removeGroup(groups: Group[], id: string): Group[] {
  const gone = groups.find((g) => g.id === id);
  if (!gone || id === REST) return groups;
  return groups.filter((g) => g.id !== id).map((g) => (g.id === REST ? { ...g, servers: [...gone.servers, ...g.servers] } : g));
}

// ---------- what the cards show ----------
/** A part this person may not see (backups, schedules, activity) is missing. */
export interface Live {
  /** null: its node doesn't answer. */
  state: string | null;
  cpu: number;
  memory: number;
  disk: number;
  uptime: number;
  /** Seconds between two samples of the last hour. */
  every: number;
  history: { cpu: number[] | null; memory: number[] | null };
  game: string;
  version?: string | null;
  icon?: string | null;
  players?: { online: number; max: number; names: string[] };
  backup?: string | null;
  next?: { name: string; at: string } | null;
  power?: { event: string; at: string; by: string | null };
}
export interface Totals {
  servers: number;
  running: number;
  unknown: number;
  cpu: number;
  memory: number;
  memory_limit: number;
  players: number;
  players_on: number;
  next: { name: string; at: string; server: string | null } | null;
}
interface LiveList {
  servers: Record<string, Live>;
  total: Totals;
}

/**
 * One request for up to 100 servers every 20 seconds, never one per server: that
 * would run into the API's limit. The last answer stays, so another view or a
 * page opened again starts from it.
 */
const POLL = 20_000;
let last: { type: string; at: number; servers: Record<string, Live>; total: Totals | null } = { type: '', at: 0, servers: {}, total: null };

export function useLive(identifiers: string[] | null, type = ''): { live: Record<string, Live>; total: Totals | null } {
  const [, redraw] = useState(0);
  const ids = identifiers?.join(',');
  useEffect(() => {
    if (ids === undefined) return;
    if (last.type !== type) last = { type, at: 0, servers: {}, total: null };
    let alive = true;
    let t: ReturnType<typeof setTimeout>;
    const load = async () => {
      if (document.visibilityState === 'visible' || !last.at) {
        try {
          // More than one part only while arranging, which has every page at once.
          const all = ids.split(',');
          for (let i = 0; i < all.length; i += 100) {
            const res = await http.get<LiveList>('/api/client/server-list/live', { servers: all.slice(i, i + 100).join(','), type });
            if (!alive) return;
            last = { type, at: Date.now(), servers: { ...last.servers, ...res.servers }, total: res.total };
            for (const [id, l] of Object.entries(res.servers)) notePower(id, l.state);
            redraw((n) => n + 1);
          }
        } catch {
          /* keep what is on screen and try again */
        }
      }
      if (alive) t = setTimeout(load, POLL);
    };
    const known = ids.split(',').every((id) => !id || last.servers[id]);
    t = setTimeout(load, known ? Math.max(0, last.at + POLL - Date.now()) : 0);
    const back = () => {
      if (document.visibilityState !== 'visible' || Date.now() - last.at < POLL) return;
      clearTimeout(t);
      load();
    };
    document.addEventListener('visibilitychange', back);
    return () => {
      alive = false;
      clearTimeout(t);
      document.removeEventListener('visibilitychange', back);
    };
  }, [ids, type]);
  return last.type === type ? { live: last.servers, total: last.total } : { live: {}, total: null };
}
