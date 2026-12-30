import { http } from '@/lib/http';
import type { NodeWork } from './client';
import { FractalItem, FractalList, items, paginated, Paginated } from './fractal';

const A = '/api/application';

export interface ListParams {
  page?: number;
  per_page?: number;
  search?: string;
  /** field used for filter[...] when searching */
  searchField?: string;
  include?: string;
  sort?: string;
  extra?: Record<string, string | number | undefined>;
}

function listQuery(p: ListParams = {}) {
  const q: Record<string, string | number | undefined> = { page: p.page, per_page: p.per_page ?? 50, include: p.include, sort: p.sort, ...p.extra };
  if (p.search && p.searchField) q[`filter[${p.searchField}]`] = p.search;
  return q;
}

function resource<T, C = Partial<T>>(base: string, defaultInclude?: string) {
  return {
    list: (p: ListParams = {}): Promise<Paginated<T>> => http.get<FractalList<T>>(base, listQuery({ include: defaultInclude, ...p })).then(paginated),
    all: async (p: ListParams = {}): Promise<T[]> => {
      const first = await http.get<FractalList<T>>(base, listQuery({ include: defaultInclude, per_page: 100, ...p }));
      const out = items(first);
      const pages = first.meta?.pagination?.total_pages ?? 1;
      for (let i = 2; i <= Math.min(pages, 20); i++) {
        out.push(...items(await http.get<FractalList<T>>(base, listQuery({ include: defaultInclude, per_page: 100, ...p, page: i }))));
      }
      return out;
    },
    get: (id: number | string, include?: string): Promise<T> => http.get<FractalItem<T>>(`${base}/${id}`, { include: include ?? defaultInclude }).then((r) => r.attributes),
    create: (body: C): Promise<T> => http.post<FractalItem<T>>(base, body).then((r) => r.attributes),
    update: (id: number | string, body: Partial<C>): Promise<T> => http.patch<FractalItem<T>>(`${base}/${id}`, body).then((r) => r.attributes),
    remove: (id: number | string) => http.delete(`${base}/${id}`),
  };
}

// ---------- types ----------
export interface AdminUser {
  id: number;
  external_id: string | null;
  uuid: string;
  username: string;
  email: string;
  first_name: string;
  last_name: string;
  language: string;
  root_admin: boolean;
  '2fa': boolean;
  created_at: string;
  updated_at: string;
  relationships?: any;
}
export interface Location {
  id: number;
  short: string;
  long: string | null;
  created_at: string;
  updated_at: string;
  relationships?: any;
}
export interface Node {
  id: number;
  uuid: string;
  public: boolean;
  name: string;
  description: string | null;
  location_id: number;
  fqdn: string;
  scheme: 'http' | 'https';
  behind_proxy: boolean;
  maintenance_mode: boolean;
  memory: number;
  memory_overallocate: number;
  disk: number;
  disk_overallocate: number;
  upload_size: number;
  daemon_listen: number;
  /** Ribbon only, present when set: the daemon listens on 127.0.0.1 and this port. */
  daemon_local_port?: number;
  daemon_sftp: number;
  daemon_base: string;
  created_at: string;
  updated_at: string;
  allocated_resources: { memory: number; disk: number };
  relationships?: any;
}
export interface AdminAllocation {
  id: number;
  ip: string;
  alias: string | null;
  port: number;
  notes: string | null;
  assigned: boolean;
  relationships?: any;
}
export interface AdminServer {
  id: number;
  external_id: string | null;
  uuid: string;
  identifier: string;
  name: string;
  description: string;
  status: string | null;
  suspended: boolean;
  limits: { memory: number; swap: number; disk: number; io: number; cpu: number; threads: string | null; oom_disabled: boolean };
  feature_limits: { databases: number; allocations: number; backups: number };
  user: number;
  node: number;
  allocation: number;
  nest: number;
  egg: number;
  container: { startup_command: string; image: string; installed: number; environment: Record<string, string>; skip_scripts?: boolean };
  updated_at: string;
  created_at: string;
  relationships?: any;
}
export interface Nest {
  id: number;
  uuid: string;
  author: string;
  name: string;
  description: string | null;
  created_at: string;
  updated_at: string;
  relationships?: any;
}
export interface EggVar {
  id: number;
  egg_id: number;
  name: string;
  description: string;
  env_variable: string;
  default_value: string;
  user_viewable: boolean;
  user_editable: boolean;
  rules: string;
  created_at?: string;
  updated_at?: string;
}
export interface Egg {
  id: number;
  uuid: string;
  name: string;
  nest: number;
  author: string;
  description: string | null;
  docker_image: string;
  docker_images: Record<string, string>;
  config: { files: Record<string, any>; startup: Record<string, any>; stop: string; logs: Record<string, any>; file_denylist: string[]; extends: number | null };
  startup: string;
  script: { privileged: boolean; install: string; entry: string; container: string; extends: number | null };
  created_at: string;
  updated_at: string;
  relationships?: any;
}
export interface ServerDatabase {
  id: number;
  server: number;
  host: number;
  database: string;
  username: string;
  remote: string;
  max_connections: number;
  created_at: string;
  updated_at: string;
  relationships?: any;
}
export interface DatabaseHost {
  id: number;
  name: string;
  host: string;
  port: number;
  username: string;
  node: number | null;
  node_id?: number | null;
  created_at: string;
  updated_at: string;
  relationships?: any;
}
export interface Mount {
  id: number;
  uuid: string;
  name: string;
  description: string | null;
  source: string;
  target: string;
  read_only: boolean;
  user_mountable: boolean;
  relationships?: any;
}
export interface AppApiKey {
  identifier: string;
  memo?: string;
  description?: string;
  allowed_ips: string[];
  last_used_at: string | null;
  created_at: string;
  [k: string]: any;
}
export interface Overview {
  version: string;
  counts: { users: number; servers: number; nodes: number; locations: number; nests: number; eggs: number };
}
export interface PanelSettings {
  app_name: string;
  locale: string;
  require_2fa: number;
  recaptcha_enabled: boolean;
  recaptcha_site_key: string;
  recaptcha_secret_key?: string;
  mail_from_address: string;
  mail_from_name: string;
  eula_auto_accept: boolean;
  startup_editing: 'off' | 'code' | 'all';
  allocation_auto_enabled: boolean;
  allocation_auto_start: number;
  allocation_auto_end: number;
  client_allocations_enabled?: boolean;
  [k: string]: any;
}
export interface NodeSystem {
  online?: boolean;
  /** Why the panel could not reach the daemon, and the address it tried. */
  reason?: string;
  url?: string;
  version?: string;
  kernel_version?: string;
  architecture?: string;
  os?: string;
  cpu_count?: number;
}

// ---------- resources ----------
export const users = resource<AdminUser, Partial<AdminUser> & { password?: string }>(`${A}/users`);
export const locations = resource<Location>(`${A}/locations`);
export const nodes = {
  ...resource<Node>(`${A}/nodes`),
  configuration: (id: number) => http.get<Record<string, any>>(`${A}/nodes/${id}/configuration`),
  system: (id: number) => http.get<any>(`${A}/nodes/${id}/system`, undefined, { timeout: 8000 }).then((r): NodeSystem => r?.attributes ?? r),
  resetToken: (id: number) => http.post<Record<string, any>>(`${A}/nodes/${id}/reset-token`),
  allocations: (id: number, p: ListParams = {}) => http.get<FractalList<AdminAllocation>>(`${A}/nodes/${id}/allocations`, listQuery({ include: 'server', ...p })).then(paginated),
  addAllocations: (id: number, body: { ip: string; alias?: string | null; ports: string[] }) => http.post(`${A}/nodes/${id}/allocations`, body),
  removeAllocation: (id: number, aid: number) => http.delete(`${A}/nodes/${id}/allocations/${aid}`),
};
export interface ServerTransfer {
  id: number;
  /** null while it runs */
  successful: boolean | null;
  new_node: number;
  new_node_name: string | null;
  progress: NodeWork | null;
  /** false: the old node can't tell; null: it didn't answer */
  progress_supported: boolean | null;
}
export const servers = {
  ...resource<AdminServer, Record<string, any>>(`${A}/servers`),
  details: (id: number, body: { name: string; user: number; external_id?: string | null; description?: string }) =>
    http.patch<FractalItem<AdminServer>>(`${A}/servers/${id}/details`, body).then((r) => r.attributes),
  build: (id: number, body: Record<string, any>) => http.patch<FractalItem<AdminServer>>(`${A}/servers/${id}/build`, body).then((r) => r.attributes),
  startup: (id: number, body: { startup: string; environment: Record<string, string>; egg: number; image: string; skip_scripts: boolean }) =>
    http.patch<FractalItem<AdminServer>>(`${A}/servers/${id}/startup`, body).then((r) => r.attributes),
  suspend: (id: number) => http.post(`${A}/servers/${id}/suspend`),
  unsuspend: (id: number) => http.post(`${A}/servers/${id}/unsuspend`),
  reinstall: (id: number) => http.post(`${A}/servers/${id}/reinstall`),
  destroy: (id: number, force: boolean) => http.delete(`${A}/servers/${id}${force ? '/force' : ''}`),
  transfer: (id: number, body: { node_id: number; allocation_id: number; allocation_additional: number[] }) => http.post(`${A}/servers/${id}/transfer`, body),
  /** The last transfer, null when there was none. */
  transferStatus: (id: number) => http.get<FractalItem<ServerTransfer | null>>(`${A}/servers/${id}/transfer`).then((r) => r.attributes),
  addMount: (id: number, mount_id: number) => http.post(`${A}/servers/${id}/mounts`, { mount_id }),
  removeMount: (id: number, mount: number) => http.delete(`${A}/servers/${id}/mounts/${mount}`),
  databases: (id: number) => http.get<FractalList<ServerDatabase>>(`${A}/servers/${id}/databases`, { include: 'host,password' }).then(items),
  createDatabase: (id: number, body: { database: string; remote: string; host: number }) => http.post(`${A}/servers/${id}/databases`, body),
  resetDatabasePassword: (id: number, db: number) => http.post(`${A}/servers/${id}/databases/${db}/reset-password`),
  deleteDatabase: (id: number, db: number) => http.delete(`${A}/servers/${id}/databases/${db}`),
};
export interface LibraryEgg {
  key: string;
  nest: string;
  name: string;
  author: string;
  description: string | null;
  installed: boolean;
}
export const eggLibrary = {
  list: () => http.get<{ data: LibraryEgg[] }>(`${A}/egg-library`).then((r) => r.data),
  add: (eggs: string[]) => http.post<{ added: number }>(`${A}/egg-library`, { eggs }).then((r) => r.added),
};
export const nests = {
  ...resource<Nest>(`${A}/nests`),
  eggs: (nest: number, include = 'variables') => http.get<FractalList<Egg>>(`${A}/nests/${nest}/eggs`, { include }).then(items),
  egg: (nest: number, egg: number, include = 'variables') => http.get<FractalItem<Egg>>(`${A}/nests/${nest}/eggs/${egg}`, { include }).then((r) => r.attributes),
  createEgg: (nest: number, body: Record<string, any>) => http.post<FractalItem<Egg>>(`${A}/nests/${nest}/eggs`, body).then((r) => r.attributes),
  importEgg: (nest: number, json: unknown) => http.post<FractalItem<Egg>>(`${A}/nests/${nest}/eggs/import`, json).then((r) => r.attributes),
  updateEgg: (nest: number, egg: number, body: Record<string, any>) => http.patch<FractalItem<Egg>>(`${A}/nests/${nest}/eggs/${egg}`, body).then((r) => r.attributes),
  deleteEgg: (nest: number, egg: number) => http.delete(`${A}/nests/${nest}/eggs/${egg}`),
  exportEgg: (nest: number, egg: number) => http.get<Record<string, any>>(`${A}/nests/${nest}/eggs/${egg}/export`),
  createVariable: (nest: number, egg: number, body: Partial<EggVar>) => http.post<FractalItem<EggVar>>(`${A}/nests/${nest}/eggs/${egg}/variables`, body).then((r) => r.attributes),
  updateVariable: (nest: number, egg: number, v: number, body: Partial<EggVar>) =>
    http.patch<FractalItem<EggVar>>(`${A}/nests/${nest}/eggs/${egg}/variables/${v}`, body).then((r) => r.attributes),
  deleteVariable: (nest: number, egg: number, v: number) => http.delete(`${A}/nests/${nest}/eggs/${egg}/variables/${v}`),
};
export const databaseHosts = resource<DatabaseHost, Record<string, any>>(`${A}/database-hosts`);
export const mounts = {
  ...resource<Mount>(`${A}/mounts`),
  addEggs: (id: number, eggs: number[]) => http.post(`${A}/mounts/${id}/eggs`, { eggs }),
  removeEggs: (id: number, eggs: number[]) => http.delete(`${A}/mounts/${id}/eggs`, { eggs }),
  addNodes: (id: number, nodes: number[]) => http.post(`${A}/mounts/${id}/nodes`, { nodes }),
  removeNodes: (id: number, nodes: number[]) => http.delete(`${A}/mounts/${id}/nodes`, { nodes }),
};
export const apiKeys = {
  list: () => http.get<FractalList<AppApiKey>>(`${A}/api-keys`).then(items),
  create: (body: Record<string, any>) => http.post<FractalItem<AppApiKey>>(`${A}/api-keys`, body).then((r) => ({ key: r.attributes, secret: (r.meta?.secret_token as string) || '' })),
  remove: (identifier: string) => http.delete(`${A}/api-keys/${identifier}`),
};
export interface UpdateCheck {
  current: string;
  latest: string | null;
  update_available: boolean;
  release_url: string | null;
  notes: string | null;
  published_at: string | null;
  checked_at: string;
  error: string | null;
}
export interface UpdateStatus {
  state: 'queued' | 'running' | 'done' | 'failed' | string;
  message: string;
  version: string | null;
  updated_at: string | null;
}
export interface UpdateInfo {
  current: string;
  commit: string | null;
  arch: string;
  repository: string;
  check: UpdateCheck | null;
  self_update: { available: boolean; reason: string };
  commands: { panel: string; wings: string };
  status: UpdateStatus | null;
}
export const updates = {
  get: () => http.get<UpdateInfo>(`${A}/update`),
  check: () => http.post<UpdateInfo>(`${A}/update/check`),
  start: (version?: string) => http.post<UpdateInfo>(`${A}/update`, version ? { version } : {}),
};
export const overview = () => http.get<any>(`${A}/overview`).then((r): Overview => r?.attributes ?? r);
export const themeApi = {
  save: (look: unknown) => http.put<{ look: unknown }>(`${A}/theme`, { look }).then((r) => r.look),
  upload: (file: Blob) => http.post<{ url: string }>(`${A}/theme/images`, file, { timeout: 120000 }).then((r) => r.url),
};
export const settings = {
  get: () => http.get<any>(`${A}/settings`).then((r): PanelSettings => r?.attributes ?? r),
  update: (body: Partial<PanelSettings>) => http.patch<any>(`${A}/settings`, body).then((r): PanelSettings => r?.attributes ?? r),
};
