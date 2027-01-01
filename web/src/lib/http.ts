import { notifyChanged } from './hooks';
// Minimal fetch wrapper that behaves like the axios setup Pterodactyl clients expect:
// session cookies, XHR header, JSON accept and the XSRF token header on writes.

export interface ApiErrorItem {
  code: string;
  status: string;
  detail: string;
  meta?: { source_field?: string; rule?: string };
}

export class ApiError extends Error {
  status: number;
  errors: ApiErrorItem[];
  fields: Record<string, string>;
  constructor(status: number, message: string, errors: ApiErrorItem[] = []) {
    super(message);
    this.status = status;
    this.errors = errors;
    this.fields = {};
    for (const e of errors) {
      const f = e.meta?.source_field;
      if (f && !this.fields[f]) this.fields[f] = e.detail;
    }
  }
}

type Params = Record<string, string | number | boolean | null | undefined | (string | number)[]>;

export interface RequestOptions {
  params?: Params;
  body?: unknown;
  headers?: Record<string, string>;
  signal?: AbortSignal;
  timeout?: number;
  /** return the raw text body instead of parsing JSON */
  text?: boolean;
  /** looks at the headers of an answer that is fine */
  onAnswer?: (res: Response) => void;
}

function readCookie(name: string): string | null {
  const m = document.cookie.match(new RegExp('(?:^|; )' + name.replace(/[\\^$.*+?()[\]{}|]/g, '\\$&') + '=([^;]*)'));
  return m ? decodeURIComponent(m[1]) : null;
}

export function buildQuery(params?: Params): string {
  if (!params) return '';
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v === undefined || v === null || v === '') continue;
    q.append(k, Array.isArray(v) ? v.join(',') : String(v));
  }
  const s = q.toString();
  return s ? '?' + s : '';
}

let csrfPromise: Promise<void> | null = null;
export function ensureCsrf(force = false): Promise<void> {
  if (!force && readCookie('XSRF-TOKEN')) return Promise.resolve();
  if (!csrfPromise || force) {
    csrfPromise = fetch('/sanctum/csrf-cookie', { credentials: 'include', headers: { 'X-Requested-With': 'XMLHttpRequest' } })
      .then(() => undefined)
      .catch(() => undefined)
      .finally(() => {
        csrfPromise = null;
      });
  }
  return csrfPromise;
}

type UnauthorizedHandler = (url: string) => void;
let onUnauthorized: UnauthorizedHandler | null = null;
export function setUnauthorizedHandler(fn: UnauthorizedHandler) {
  onUnauthorized = fn;
}

export async function request<T = any>(method: string, url: string, opts: RequestOptions = {}): Promise<T> {
  const headers: Record<string, string> = {
    'X-Requested-With': 'XMLHttpRequest',
    Accept: 'application/json',
    ...opts.headers,
  };
  let body: BodyInit | undefined;
  if (opts.body !== undefined) {
    if (typeof opts.body === 'string') {
      body = opts.body;
      headers['Content-Type'] ??= 'text/plain';
    } else if (opts.body instanceof FormData || opts.body instanceof Blob) {
      body = opts.body;
    } else {
      body = JSON.stringify(opts.body);
      headers['Content-Type'] = 'application/json';
    }
  }
  if (method !== 'GET' && method !== 'HEAD') {
    await ensureCsrf();
    const token = readCookie('XSRF-TOKEN');
    if (token) headers['X-XSRF-TOKEN'] = token;
  }

  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(new DOMException('timeout', 'TimeoutError')), opts.timeout ?? 30000);
  opts.signal?.addEventListener('abort', () => ctrl.abort(opts.signal!.reason));

  let res: Response;
  try {
    res = await fetch(url + buildQuery(opts.params), { method, headers, body, credentials: 'include', signal: ctrl.signal });
  } catch (e: any) {
    clearTimeout(timer);
    if (e?.name === 'AbortError' && opts.signal?.aborted) throw e;
    if (ctrl.signal.aborted) throw new ApiError(0, 'The request timed out. The server may still be processing it.');
    throw new ApiError(0, 'Could not reach the server. Check your connection and try again.');
  }
  clearTimeout(timer);

  if (res.ok && method !== 'GET' && method !== 'HEAD' && !url.includes('/auth/')) notifyChanged();
  if (res.ok) opts.onAnswer?.(res);
  if (res.status === 204) return undefined as T;
  const ctype = res.headers.get('content-type') || '';
  const raw = await res.text();
  let data: any = raw;
  if (!opts.text || !res.ok) {
    if (ctype.includes('json') || /^\s*[{[]/.test(raw)) {
      try {
        data = raw ? JSON.parse(raw) : null;
      } catch {
        /* keep text */
      }
    }
  }

  if (!res.ok) {
    const errors: ApiErrorItem[] = Array.isArray(data?.errors) ? data.errors : [];
    let message = errors[0]?.detail || (typeof data?.error === 'string' ? data.error : '') || (typeof data?.message === 'string' ? data.message : '');
    if (!message) message = res.status === 404 ? 'The requested resource could not be found.' : `Request failed (${res.status} ${res.statusText}).`;
    if (res.status === 419) {
      // CSRF token mismatch: refresh the cookie so the next attempt works.
      ensureCsrf(true);
      message = 'Your session token expired. Please try again.';
    }
    if (res.status === 401 && onUnauthorized) onUnauthorized(url);
    throw new ApiError(res.status, message, errors);
  }
  return data as T;
}

export const http = {
  get: <T = any>(url: string, params?: Params, opts: RequestOptions = {}) => request<T>('GET', url, { ...opts, params }),
  post: <T = any>(url: string, body?: unknown, opts: RequestOptions = {}) => request<T>('POST', url, { ...opts, body }),
  put: <T = any>(url: string, body?: unknown, opts: RequestOptions = {}) => request<T>('PUT', url, { ...opts, body }),
  patch: <T = any>(url: string, body?: unknown, opts: RequestOptions = {}) => request<T>('PATCH', url, { ...opts, body }),
  delete: <T = any>(url: string, body?: unknown, opts: RequestOptions = {}) => request<T>('DELETE', url, { ...opts, body }),
};

export function errorMessage(e: unknown): string {
  if (e instanceof ApiError || e instanceof Error) return e.message;
  return String(e);
}

/** Upload to a signed daemon URL with progress. */
export function uploadWithProgress(url: string, form: FormData, onProgress?: (loaded: number, total: number) => void, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open('POST', url);
    xhr.upload.onprogress = (ev) => onProgress?.(ev.loaded, ev.total);
    xhr.onload = () => {
      if (xhr.status >= 200 && xhr.status < 300) return resolve();
      let msg = `Upload failed (${xhr.status}).`;
      try {
        const d = JSON.parse(xhr.responseText);
        msg = d?.errors?.[0]?.detail || d?.error || msg;
      } catch {
        /* ignore */
      }
      reject(new ApiError(xhr.status, msg));
    };
    xhr.onerror = () => reject(new ApiError(0, 'Upload failed: the node could not be reached.'));
    xhr.onabort = () => reject(new ApiError(0, 'Upload cancelled.'));
    signal?.addEventListener('abort', () => xhr.abort());
    xhr.send(form);
  });
}
