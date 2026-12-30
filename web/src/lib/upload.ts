import { files as api } from '@/api/client';
import { ApiError, errorMessage, uploadWithProgress } from './http';
import { basename, dirname, join } from './files';

// Whole folders. One request per file would run into the panel's request limit, and
// one request for everything into the size limit of proxies, so files go in batches.

const BATCH_BYTES = 40 * 1024 * 1024;
const BATCH_FILES = 60;
const AT_ONCE = 2;
export const MAX_FOLDER_FILES = 20000;

export interface FolderFile {
  file: File;
  /** from the place it is uploaded to, "world/region/r.0.0.mca" */
  path: string;
}
export interface Folder {
  name: string;
  files: FolderFile[];
  /** folders with nothing in them */
  empty: string[];
}

/** What a folder picker gives. It says nothing about empty folders. */
export function pickedFolders(list: FileList): Folder[] {
  const out = new Map<string, Folder>();
  for (const file of Array.from(list)) {
    const path = file.webkitRelativePath || file.name;
    const name = path.split('/')[0];
    let f = out.get(name);
    if (!f) out.set(name, (f = { name, files: [], empty: [] }));
    f.files.push({ file, path });
  }
  return [...out.values()];
}

const asFile = (e: FileSystemFileEntry) => new Promise<File>((ok, no) => e.file(ok, no));
async function children(e: FileSystemDirectoryEntry): Promise<FileSystemEntry[]> {
  const reader = e.createReader();
  const out: FileSystemEntry[] = [];
  // It gives a part each time, and nothing when that was all.
  for (;;) {
    const part = await new Promise<FileSystemEntry[]>((ok, no) => reader.readEntries(ok, no));
    if (!part.length) return out;
    out.push(...part);
  }
}

/** What was dropped. Call it right in the event: the list is gone after it. */
export function dropped(dt: DataTransfer): Promise<{ files: File[]; folders: Folder[] }> {
  const entries = Array.from(dt.items || [])
    .filter((i) => i.kind === 'file')
    .map((i) => i.webkitGetAsEntry?.() ?? null);
  const plain = Array.from(dt.files);
  return (async () => {
    if (!entries.some((e) => e?.isDirectory)) return { files: plain, folders: [] };
    const files: File[] = [];
    const folders: Folder[] = [];
    for (const e of entries) {
      if (e?.isFile) files.push(await asFile(e as FileSystemFileEntry));
      if (!e?.isDirectory) continue;
      const folder: Folder = { name: e.name, files: [], empty: [] };
      const todo: [FileSystemDirectoryEntry, string][] = [[e as FileSystemDirectoryEntry, e.name]];
      while (todo.length && folder.files.length <= MAX_FOLDER_FILES) {
        const [dir, path] = todo.pop()!;
        const list = await children(dir);
        if (!list.length) folder.empty.push(path);
        for (const c of list) {
          if (c.isDirectory) todo.push([c as FileSystemDirectoryEntry, `${path}/${c.name}`]);
          else folder.files.push({ file: await asFile(c as FileSystemFileEntry), path: `${path}/${c.name}` });
        }
      }
      folders.push(folder);
    }
    return { files, folders };
  })();
}

interface Batch {
  /** below the target; '' when the names hold the folders */
  directory: string;
  files: FolderFile[];
}
const sizeOf = (l: FolderFile[]) => l.reduce((n, f) => n + f.file.size, 0);

/** `paths`: the node makes folders out of "a/b.txt". Others would drop the "a/". */
function batches(files: FolderFile[], paths: boolean): Batch[] {
  const groups = new Map<string, FolderFile[]>();
  for (const f of files) {
    const key = paths ? '' : dirname(f.path).slice(1);
    const g = groups.get(key);
    if (g) g.push(f);
    else groups.set(key, [f]);
  }
  const out: Batch[] = [];
  for (const [directory, all] of groups) {
    let now: FolderFile[] = [];
    let size = 0;
    for (const f of all) {
      if (now.length && (now.length >= BATCH_FILES || size + f.file.size > BATCH_BYTES)) {
        out.push({ directory, files: now });
        now = [];
        size = 0;
      }
      now.push(f);
      size += f.file.size;
    }
    if (now.length) out.push({ directory, files: now });
  }
  return out;
}

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
/** Waits its turn when the panel says that these are too many requests. */
async function patient<T>(call: () => Promise<T>, signal: AbortSignal): Promise<T> {
  for (let i = 0; ; i++) {
    try {
      return await call();
    } catch (e) {
      if (!(e instanceof ApiError) || e.status !== 429 || i >= 30 || signal.aborted) throw e;
      await wait(5000);
    }
  }
}

export interface FolderProgress {
  loaded: number;
  files: number;
}

/** Uploads a folder with everything in it. Gives what didn't make it. */
export async function uploadFolder(
  server: string,
  target: string,
  folder: Folder,
  paths: boolean,
  onProgress: (p: FolderProgress) => void,
  signal: AbortSignal
): Promise<{ path: string; why: string }[]> {
  const failed: { path: string; why: string }[] = [];
  const queue = batches(folder.files, paths);
  const going = new Map<Batch, number>();
  let loaded = 0;
  let files = 0;
  const tell = () => onProgress({ loaded: loaded + [...going.values()].reduce((a, b) => a + b, 0), files });

  const send = async (b: Batch) => {
    const size = sizeOf(b.files);
    going.set(b, 0);
    try {
      const url = await patient(() => api.uploadUrl(server), signal);
      if (signal.aborted) throw new ApiError(0, 'Upload cancelled.');
      const form = new FormData();
      for (const f of b.files) form.append('files', f.file, paths ? f.path : basename(f.path));
      const to = `${url}${url.includes('?') ? '&' : '?'}directory=${encodeURIComponent(join(target, b.directory))}`;
      const report = (n: number, total: number) => {
        going.set(b, total ? Math.min(size, (n / total) * size) : 0);
        tell();
      };
      await uploadWithProgress(to, form, report, signal);
      going.delete(b);
      loaded += size;
      files += b.files.length;
    } catch (e) {
      going.delete(b);
      if (signal.aborted) return;
      // One bad file ends its whole request: find out which, and get the others over.
      if (b.files.length > 1 && e instanceof ApiError && e.status > 0) {
        const half = Math.ceil(b.files.length / 2);
        await send({ ...b, files: b.files.slice(0, half) });
        await send({ ...b, files: b.files.slice(half) });
        return;
      }
      failed.push(...b.files.map((f) => ({ path: f.path, why: errorMessage(e) })));
    }
    tell();
  };
  const worker = async () => {
    for (let b = queue.shift(); b && !signal.aborted; b = queue.shift()) await send(b);
  };
  await Promise.all(Array.from({ length: AT_ONCE }, worker));
  for (const path of folder.empty) {
    if (signal.aborted) break;
    try {
      await patient(() => api.createFolder(server, target, path), signal);
    } catch (e) {
      failed.push({ path: `${path}/`, why: errorMessage(e) });
    }
  }
  return failed;
}
