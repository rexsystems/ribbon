import type { FileObject } from '@/api/client';

const ARCHIVES = new Set([
  'application/vnd.rar',
  'application/x-rar-compressed',
  'application/x-tar',
  'application/x-br',
  'application/x-bzip2',
  'application/gzip',
  'application/x-gzip',
  'application/x-lzip',
  'application/x-sz',
  'application/x-xz',
  'application/zstd',
  'application/zip',
  'application/x-7z-compressed',
]);
const ARCHIVE_EXT = /\.(zip|tar|tgz|gz|bz2|tbz2|xz|txz|zst|7z|rar|lz4|br)$/i;

export function isArchive(f: FileObject): boolean {
  return f.is_file && (ARCHIVES.has(f.mimetype) || ARCHIVE_EXT.test(f.name));
}

const TEXT_NAME = /\.(txt|log|cfg|conf|ini|properties|ya?ml|json|json5|toml|xml|sh|bash|env|md|lua|js|mjs|ts|py|csv|sk|html?|css|nbt\.txt)$|^(eula|\.env|dockerfile|makefile)/i;

export function isEditable(f: FileObject): boolean {
  if (!f.is_file || isArchive(f)) return false;
  const m = f.mimetype || '';
  if (m === 'application/jar' || m === 'application/java-archive' || m === 'inode/directory') return false;
  // Wings reports some plain text files (no extension, odd extension) as octet-stream.
  if (m === 'application/octet-stream') return TEXT_NAME.test(f.name);
  if (/^image\/(?!svg\+xml)/.test(m) || /^(video|audio|font)\//.test(m)) return false;
  return true;
}

const PICTURE_TYPES = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp', 'image/avif', 'image/bmp', 'image/x-icon', 'image/vnd.microsoft.icon']);
/** What the panel shows as a picture. Not SVG: that one can hold scripts. */
export const isPicture = (f: FileObject): boolean => f.is_file && PICTURE_TYPES.has((f.mimetype || '').split(';')[0]);
export const isImageName = (path: string): boolean => /\.(png|jpe?g|gif|webp|avif|bmp|ico)$/i.test(path);
/** Larger ones are downloaded: they would only fill the memory of the browser. */
export const MAX_PICTURE = 50 * 1024 * 1024;

export function join(dir: string, name: string): string {
  const d = dir.endsWith('/') ? dir : dir + '/';
  return (d + name).replace(/\/+/g, '/');
}

export function normalize(p: string): string {
  const out: string[] = [];
  for (const part of p.split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') out.pop();
    else out.push(part);
  }
  return '/' + out.join('/');
}

export function dirname(p: string): string {
  const n = normalize(p);
  const i = n.lastIndexOf('/');
  return i <= 0 ? '/' : n.slice(0, i);
}

export function basename(p: string): string {
  const n = normalize(p);
  return n.slice(n.lastIndexOf('/') + 1);
}

export function sortFiles(list: FileObject[]): FileObject[] {
  return [...list].sort((a, b) => (a.is_file === b.is_file ? a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' }) : a.is_file ? 1 : -1));
}

/** Convert symbolic mode like -rw-r--r-- to 644. Falls back to mode_bits. */
export function octal(f: FileObject): string {
  if (f.mode_bits) return String(f.mode_bits).slice(-3);
  const m = f.mode.slice(-9);
  let out = '';
  for (let i = 0; i < 9; i += 3) {
    let n = 0;
    if (m[i] === 'r') n += 4;
    if (m[i + 1] === 'w') n += 2;
    if (m[i + 2] === 'x' || m[i + 2] === 's') n += 1;
    out += n;
  }
  return out;
}
