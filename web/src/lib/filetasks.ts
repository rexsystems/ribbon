import { signal } from '@preact/signals';
import { useEffect } from 'preact/hooks';
import { files as api, FileOperation, FileOperationKind } from '@/api/client';
import { invalidate, useApi } from './hooks';
import { ApiError } from './http';
import { basename, normalize } from './files';
import { toast } from './toast';

// Archives being made or unpacked and files being downloaded or copied by the node. They go
// on when the page is left, so what is known about them lives here and not in the
// page, and it is asked for until everything started in this tab has ended.

export interface FileTask {
  key: number;
  /** the node's id for it; null until the node has answered */
  id: string | null;
  kind: FileOperationKind;
  state: 'starting' | 'running' | 'done' | 'failed';
  directory: string;
  files: string[];
  count: number;
  checking: boolean;
  bytes: number | null;
  total: number | null;
  progress: number | null;
  result: string | null;
  error: string | null;
  /** started in this tab */
  mine: boolean;
}

export interface FileTasks {
  tasks: FileTask[];
  /** false: the node can't tell how far an archive is */
  supported: boolean;
}

interface Watch {
  /** pages that show the list now */
  pages: number;
  timer?: ReturnType<typeof setTimeout>;
  asking: Promise<void> | null;
  failures: number;
  /** polls left that come quickly, for work that takes a moment */
  quick: number;
}

const NONE: FileTasks = { tasks: [], supported: true };
const state = signal<Record<string, FileTasks>>({});
const watches = new Map<string, Watch>();
let seq = 0;

const read = (server: string) => state.value[server] || NONE;
const write = (server: string, next: Partial<FileTasks>) => {
  state.value = { ...state.value, [server]: { ...read(server), ...next } };
};
const update = (server: string, key: number, next: Partial<FileTask>) => write(server, { tasks: read(server).tasks.map((t) => (t.key === key ? { ...t, ...next } : t)) });
const isActive = (t: FileTask) => t.state === 'starting' || t.state === 'running';

function watchOf(server: string): Watch {
  let w = watches.get(server);
  if (!w) watches.set(server, (w = { pages: 0, asking: null, failures: 0, quick: 0 }));
  return w;
}

// Which ones this tab started, also after it was reloaded.
const MINE = 'ribbon-file-tasks';
function mineIds(): string[] {
  try {
    const v = JSON.parse(sessionStorage.getItem(MINE) || '[]');
    return Array.isArray(v) ? v : [];
  } catch {
    return [];
  }
}
function setMine(id: string, on: boolean) {
  const rest = mineIds().filter((x) => x !== id);
  try {
    sessionStorage.setItem(MINE, JSON.stringify(on ? [...rest.slice(-30), id] : rest));
  } catch {
    /* private mode */
  }
}

const same = (a: Pick<FileTask, 'kind' | 'directory' | 'files' | 'count'>, b: Pick<FileTask, 'kind' | 'directory' | 'files' | 'count'>) =>
  a.kind === b.kind && a.directory === b.directory && a.count === b.count && a.files.slice(0, 5).join('/') === b.files.slice(0, 5).join('/');

/** "world", or "world and 2 more". */
export function taskName(t: Pick<FileTask, 'files' | 'count'>): string {
  const first = t.files[0] ? basename(t.files[0]) : '';
  if (!first) return t.count === 1 ? 'a file' : `${t.count} items`;
  return t.count > 1 ? `${first} and ${t.count - 1} more` : first;
}

const fields = (op: FileOperation) => ({ checking: op.checking, bytes: op.bytes, total: op.total, progress: op.progress });

function drop(server: string, key: number) {
  write(server, { tasks: read(server).tasks.filter((t) => t.key !== key) });
}
export const dismissTask = drop;

const DONE: Record<FileOperationKind, (t: FileTask) => string> = {
  compress: (t) => (t.result ? `Archive created: ${t.result}` : 'Archive created.'),
  decompress: (t) => `${taskName(t)} was extracted.`,
  pull: (t) => `${t.result || taskName(t)} was downloaded.`,
  copy: (t) => (t.result ? `Copied to ${t.result}.` : `${taskName(t)} was copied.`),
};
const FAILED: Record<FileOperationKind, (t: FileTask) => string> = {
  compress: (t) => `Could not compress ${taskName(t)}`,
  decompress: (t) => `Could not extract ${taskName(t)}`,
  pull: (t) => `Could not download ${taskName(t)}`,
  copy: (t) => `Could not copy ${taskName(t)}`,
};

/** Shows how it ended. Who started it is told wherever they are in the panel. */
function end(server: string, key: number, how: { result?: string | null; error?: string | null }) {
  const t = read(server).tasks.find((x) => x.key === key);
  if (!t || !isActive(t)) return;
  const next: FileTask = { ...t, state: how.error ? 'failed' : 'done', result: how.result ?? null, error: how.error ?? null };
  update(server, key, next);
  if (t.id) setMine(t.id, false);
  if (t.mine) {
    if (how.error) toast(`${FAILED[t.kind](next)}: ${how.error}`, 'danger', 8000);
    else toast(DONE[t.kind](next));
  }
  // A failure stays until it is dismissed for who started it.
  if (!how.error || !t.mine) setTimeout(() => drop(server, key), how.error ? 12000 : 3500);
  invalidate(`files:${server}:`);
}

const LOST = 'the node lost track of it, most likely because it restarted. Look at the folder before you try again.';

function apply(server: string, ops: FileOperation[], supported: boolean, known: Set<string>) {
  const byId = new Map(ops.map((o) => [o.id, o]));
  const mine = new Set(mineIds());
  write(server, { supported });
  for (const t of read(server).tasks) {
    if (t.state !== 'running' || !t.id) continue;
    const op = byId.get(t.id);
    if (op?.state === 'running') update(server, t.key, { ...fields(op), ...(op.files.length ? { files: op.files } : {}) });
    else if (op) end(server, t.key, op.state === 'done' ? { result: op.result } : { error: op.error || 'the node did not say why.' });
    else if (!known.has(t.id)) continue; // started after the node was asked
    else if (supported) end(server, t.key, { error: LOST });
    else {
      // An older node drops a download from its list however it ended.
      drop(server, t.key);
      setMine(t.id, false);
      if (t.mine) toast.info(`The node is done with ${taskName(t)}. If it isn't in the folder, the download failed.`);
      invalidate(`files:${server}:`);
    }
  }
  const here = read(server).tasks;
  const fresh: FileTask[] = [];
  for (const op of ops) {
    if (here.some((t) => t.id === op.id)) continue;
    if (op.state !== 'running' && !mine.has(op.id)) continue;
    const t: FileTask = { key: ++seq, id: op.id, kind: op.kind, state: 'running', directory: normalize(op.directory || '/'), files: op.files, count: op.file_count, ...fields(op), result: null, error: null, mine: mine.has(op.id) };
    // The answer to the request that started it is still on its way.
    if (here.some((x) => x.state === 'starting' && same(x, t))) continue;
    fresh.push(t);
  }
  if (!fresh.length) return;
  write(server, { tasks: [...read(server).tasks, ...fresh] });
  for (const t of fresh) {
    const op = byId.get(t.id!)!;
    if (op.state !== 'running') end(server, t.key, op.state === 'done' ? { result: op.result } : { error: op.error || 'the node did not say why.' });
  }
}

function ask(server: string): Promise<void> {
  const w = watchOf(server);
  if (w.asking) return w.asking;
  const known = new Set(read(server).tasks.flatMap((t) => (t.state === 'running' && t.id ? [t.id] : [])));
  w.asking = api
    .operations(server)
    .then(
      (r) => {
        w.failures = 0;
        apply(server, r.operations, r.supported, known);
      },
      () => {
        w.failures++;
      }
    )
    .finally(() => {
      w.asking = null;
      plan(server);
    });
  return w.asking;
}

/** When to ask again, if at all. */
function plan(server: string) {
  const w = watchOf(server);
  clearTimeout(w.timer);
  const { tasks, supported } = read(server);
  if (!w.pages && !tasks.some((t) => t.mine && isActive(t))) return;
  let ms = tasks.some(isActive) ? 1500 : supported ? 15000 : 60000;
  if (w.quick > 0) {
    w.quick--;
    ms = 400;
  }
  if (w.failures) ms = Math.min(30000, ms * 2 ** Math.min(w.failures, 5));
  const tick = () => {
    if (document.visibilityState !== 'visible') w.timer = setTimeout(tick, 3000);
    else ask(server);
  };
  w.timer = setTimeout(tick, ms);
}

/** What the node works on for this server, kept up to date while the page shows it. */
export function useFileTasks(server: string): FileTasks {
  useEffect(() => {
    const w = watchOf(server);
    w.pages++;
    return () => {
      w.pages--;
      plan(server);
    };
  }, [server]);
  // Asked for again like every other list: coming back to the tab, or a change in another one.
  useApi(`filetasks:${server}`, () => ask(server).then(() => true));
  return state.value[server] || NONE;
}

type What = { kind: FileOperationKind; directory: string; files: string[] };
const task = (what: What): FileTask => ({
  key: ++seq,
  id: null,
  kind: what.kind,
  state: 'starting',
  directory: normalize(what.directory),
  files: what.files,
  count: what.files.length,
  checking: false,
  bytes: null,
  total: null,
  progress: null,
  result: null,
  error: null,
  mine: true,
});

/** The node has accepted it under this id. */
function follow(server: string, t: FileTask, id: string) {
  setMine(id, true);
  const tasks = read(server).tasks.filter((x) => x.key !== t.key && x.id !== id);
  write(server, { tasks: [...tasks, { ...t, id, state: 'running' }] });
  watchOf(server).quick = 3;
  plan(server);
}
export const followTask = (server: string, what: What, id: string) => follow(server, task(what), id);

/** Something between the panel and the browser gave up, not the panel or the node. */
const cutOff = (e: unknown) => e instanceof ApiError && !e.errors.length && (e.status === 0 || e.status >= 500);

/** `call` gives the node's id for the work, or null when it is already finished. */
export async function startTask(server: string, what: What, call: () => Promise<string | null>) {
  const t = task(what);
  if (read(server).tasks.some((x) => isActive(x) && same(x, t))) return toast.info('That is already being done.');
  write(server, { tasks: [...read(server).tasks, t] });
  try {
    const id = await call();
    if (id) follow(server, t, id);
    else end(server, t.key, {});
  } catch (e) {
    if (!cutOff(e)) {
      drop(server, t.key);
      toast.error(e);
      return;
    }
    // It may have started all the same: then it is in the node's list.
    drop(server, t.key);
    await watchOf(server).asking;
    await ask(server);
    const found = read(server).tasks.find((x) => isActive(x) && x.id && same(x, t));
    if (found) {
      setMine(found.id!, true);
      return update(server, found.key, { mine: true });
    }
    write(server, { tasks: [...read(server).tasks, t] });
    end(server, t.key, { error: 'the connection was cut before the node answered. It may still be working on it, so look at the folder in a while.' });
  }
}
