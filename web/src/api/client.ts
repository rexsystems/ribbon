import { http } from '@/lib/http';
import { FractalItem, FractalList, items, paginated, Paginated } from './fractal';

const S = (id: string) => `/api/client/servers/${id}`;

// ---------- types (raw API shapes) ----------
export interface Allocation {
  id: number;
  ip: string;
  ip_alias: string | null;
  port: number;
  notes: string | null;
  is_default: boolean;
}
export interface EggVariable {
  name: string;
  description: string;
  env_variable: string;
  default_value: string;
  server_value: string | null;
  is_editable: boolean;
  rules: string;
}
export interface Server {
  server_owner: boolean;
  identifier: string;
  internal_id: number;
  uuid: string;
  name: string;
  node: string;
  is_node_under_maintenance: boolean;
  sftp_details: { ip: string; port: number };
  description: string;
  limits: { memory: number; swap: number; disk: number; io: number; cpu: number; threads: string | null; oom_disabled?: boolean };
  invocation: string;
  docker_image: string;
  egg_features: string[] | null;
  feature_limits: { databases: number; allocations: number; backups: number };
  status: string | null;
  is_suspended: boolean;
  is_installing: boolean;
  is_transferring: boolean;
  relationships?: Record<string, any>;
}
/** `relationships.owner` of a server, only sent to admins who ask for it. */
export interface ServerOwner {
  id: number;
  uuid: string;
  username: string;
  email: string;
  name: string;
}
export interface ServerWithMeta {
  server: Server;
  allocations: Allocation[];
  variables: EggVariable[];
  permissions: string[];
  isOwner: boolean;
  /** pages of the extensions that are on and fit this server */
  extensions: { id: string; label: string }[];
}
export interface Resources {
  current_state: string;
  is_suspended: boolean;
  resources: {
    memory_bytes: number;
    cpu_absolute: number;
    disk_bytes: number;
    network_rx_bytes: number;
    network_tx_bytes: number;
    uptime: number;
  };
}
export interface FileObject {
  name: string;
  mode: string;
  mode_bits: string;
  size: number;
  is_file: boolean;
  is_symlink: boolean;
  mimetype: string;
  created_at: string;
  modified_at: string;
}
export interface Database {
  id: string;
  host: { address: string; port: number };
  name: string;
  username: string;
  connections_from: string;
  max_connections: number;
  password?: string;
}
export interface Task {
  id: number;
  sequence_id: number;
  action: 'command' | 'power' | 'backup' | string;
  payload: string;
  time_offset: number;
  is_queued: boolean;
  continue_on_failure: boolean;
  created_at: string;
  updated_at: string;
}
export interface Schedule {
  id: number;
  name: string;
  cron: { day_of_week: string; day_of_month: string; month: string; hour: string; minute: string };
  is_active: boolean;
  is_processing: boolean;
  only_when_online: boolean;
  last_run_at: string | null;
  next_run_at: string | null;
  created_at: string;
  updated_at: string;
  tasks: Task[];
}
export interface Subuser {
  uuid: string;
  username: string;
  email: string;
  image: string;
  '2fa_enabled': boolean;
  created_at: string;
  permissions: string[];
}
export interface Backup {
  uuid: string;
  is_successful: boolean;
  is_locked: boolean;
  name: string;
  ignored_files: string[];
  checksum: string | null;
  bytes: number;
  created_at: string;
  completed_at: string | null;
}
export interface ActivityLog {
  id: string;
  batch: string | null;
  event: string;
  is_api: boolean;
  ip: string | null;
  description: string | null;
  properties: Record<string, any>;
  has_additional_metadata: boolean;
  timestamp: string;
  relationships?: { actor?: FractalItem<{ username: string; email: string; image?: string }> | { object: 'null_resource' } };
}
export interface ApiKey {
  identifier: string;
  description: string;
  allowed_ips: string[];
  last_used_at: string | null;
  created_at: string;
}
export interface SshKey {
  name: string;
  fingerprint: string;
  public_key: string;
  created_at: string;
}
export type PermissionMap = Record<string, { description: string; keys: Record<string, string> }>;

// ---------- auth ----------
export const auth = {
  login: (user: string, password: string, recaptcha?: string | null) =>
    http.post<{ data: { complete: boolean; intended?: string; user?: any; confirmation_token?: string } }>('/auth/login', {
      user,
      password,
      'g-recaptcha-response': recaptcha ?? null,
    }),
  checkpoint: (token: string, code: string, recovery: boolean) =>
    http.post<{ data: { complete: boolean; intended?: string; user?: any } }>(
      '/auth/login/checkpoint',
      recovery ? { confirmation_token: token, recovery_token: code } : { confirmation_token: token, authentication_code: code }
    ),
  logout: () => http.post('/auth/logout'),
  forgot: (email: string, recaptcha?: string | null) => http.post<{ status: string }>('/auth/password', { email, 'g-recaptcha-response': recaptcha ?? null }),
  reset: (token: string, email: string, password: string, password_confirmation: string) =>
    http.post<{ success: boolean; redirect_to?: string; send_to_login?: boolean }>('/auth/password/reset', { token, email, password, password_confirmation }),
};

// ---------- servers ----------
export async function listServers(params: { query?: string; page?: number; type?: string; per_page?: number; include?: string; arrange?: string; closed?: string }): Promise<Paginated<Server>> {
  const res = await http.get<FractalList<Server>>('/api/client', {
    'filter[*]': params.query || undefined,
    page: params.page,
    type: params.type,
    per_page: params.per_page,
    include: params.include,
    arrange: params.arrange,
    closed: params.closed,
  });
  return paginated(res);
}

export async function getServer(id: string): Promise<ServerWithMeta> {
  const res = await http.get<FractalItem<Server>>(S(id), { include: 'egg,subusers' });
  const a = res.attributes;
  return {
    server: a,
    allocations: (a.relationships?.allocations?.data || []).map((d: any) => d.attributes),
    variables: (a.relationships?.variables?.data || []).map((d: any) => d.attributes),
    isOwner: !!res.meta?.is_server_owner,
    permissions: res.meta?.is_server_owner ? ['*'] : res.meta?.user_permissions || [],
    extensions: res.meta?.extensions || [],
  };
}

export const getResources = (id: string) =>
  http.get<FractalItem<Resources>>(`${S(id)}/resources`).then((r) => {
    const a = r.attributes;
    if (a?.resources && a.resources.disk_bytes < 0) a.resources.disk_bytes = 0;
    return a;
  });
export const getWebsocket = (id: string) => http.get<{ data: { token: string; socket: string } }>(`${S(id)}/websocket`).then((r) => r.data);
export const sendCommand = (id: string, command: string) => http.post(`${S(id)}/command`, { command });
export const setPower = (id: string, signal: string) => http.post(`${S(id)}/power`, { signal });

// ---------- files ----------
export type FileOperationKind = 'compress' | 'decompress' | 'pull' | 'copy';
export interface FileOperation {
  id: string;
  kind: FileOperationKind;
  state: 'running' | 'done' | 'failed';
  directory: string | null;
  files: string[];
  file_count: number;
  /** the archive is being read through to see whether it fits */
  checking: boolean;
  bytes: number | null;
  total: number | null;
  progress: number | null;
  result: string | null;
  error: string | null;
}
/** The id of what the node goes on with, or null when it has finished already (an older node). */
const operationId = (r: any): string | null => (r?.object === 'file_operation' ? r.attributes.id : null);

const HASH = 'x-file-hash';
export interface TrashEntry {
  id: string;
  path: string;
  size: number;
  directory: boolean;
  deleted_at: string;
}
export interface Trash {
  /** newest first */
  entries: TrashEntry[];
  /** false: the node only deletes for good */
  supported: boolean;
  size: number;
  days: number;
}
export interface FoundFile {
  path: string;
  directory: boolean;
  size: number;
  name: boolean;
  /** `start` and `end` count characters of `text` */
  lines: { line: number; text: string; start: number; end: number }[];
  more_lines: boolean;
}
export interface FileSearch {
  files: FoundFile[];
  searched: number;
  too_big: number;
  stopped: 'time' | 'results' | null;
}

export const files = {
  operations: (id: string) =>
    http.get<FractalList<FileOperation>>(`${S(id)}/files/operations`).then((r) => ({ operations: items(r), supported: r?.meta?.supported !== false })),
  list: (id: string, directory: string) => http.get<FractalList<FileObject>>(`${S(id)}/files/list`, { directory }).then(items),
  contents: (id: string, file: string, onHash?: (hash: string | null) => void) =>
    http.get<string>(`${S(id)}/files/contents`, { file }, { text: true, timeout: 60000, onAnswer: (r) => onHash?.(r.headers.get(HASH)) }),
  /** `expect`: the hash of what it was when it was opened, or 'none' when there was no such file.
   *  Then it fails with FileChangedException when that isn't so any more. */
  write: async (id: string, file: string, content: string, expect?: string | null) => {
    let hash: string | null = null;
    await http.post(`${S(id)}/files/write`, content, { params: { file, expect }, headers: { 'Content-Type': 'text/plain' }, timeout: 60000, onAnswer: (r) => (hash = r.headers.get(HASH)) });
    return hash as string | null;
  },
  /** `view`: to show it, not to take it along. */
  download: (id: string, file: string, view?: boolean) => http.get<FractalItem<{ url: string }>>(`${S(id)}/files/download`, { file, view }).then((r) => r.attributes.url),
  trash: (id: string) =>
    http.get<FractalList<TrashEntry>>(`${S(id)}/files/trash`).then((r): Trash => ({
      entries: items(r).map((e) => ({ ...e, deleted_at: new Date((e.deleted_at as unknown as number) * 1000).toISOString() })),
      supported: r?.meta?.supported === true,
      size: r?.meta?.size ?? 0,
      days: r?.meta?.days ?? 7,
    })),
  moveToTrash: (id: string, root: string, list: string[]) => http.post(`${S(id)}/files/trash`, { root, files: list }, { timeout: 60000 }),
  /** Gives where they are now: another name when the old one is taken. */
  restoreTrash: (id: string, entries: string[]) => http.post<FractalItem<{ files: string[] }>>(`${S(id)}/files/trash/restore`, { entries }, { timeout: 60000 }).then((r) => r.attributes.files),
  /** null for everything */
  emptyTrash: (id: string, entries: string[] | null) => http.post(`${S(id)}/files/trash/delete`, entries ? { entries } : { all: true }, { timeout: 60000 }),
  search: (id: string, body: { directory: string; query: string; case_sensitive: boolean; text: boolean }, signal?: AbortSignal) =>
    http.post<FractalItem<FileSearch>>(`${S(id)}/files/search`, body, { timeout: 40000, signal }).then((r) => r.attributes),
  uploadUrl: (id: string) => http.get<FractalItem<{ url: string }>>(`${S(id)}/files/upload`).then((r) => r.attributes.url),
  rename: (id: string, root: string, list: { from: string; to: string }[]) => http.put(`${S(id)}/files/rename`, { root, files: list }),
  copy: (id: string, location: string) => http.post(`${S(id)}/files/copy`, { location, background: true }, { timeout: 900000 }).then(operationId),
  remove: (id: string, root: string, list: string[]) => http.post(`${S(id)}/files/delete`, { root, files: list }),
  createFolder: (id: string, root: string, name: string) => http.post(`${S(id)}/files/create-folder`, { root, name }),
  compress: (id: string, root: string, list: string[]) =>
    http.post(`${S(id)}/files/compress`, { root, files: list, background: true }, { timeout: 900000 }).then(operationId),
  decompress: (id: string, root: string, file: string) => http.post(`${S(id)}/files/decompress`, { root, file, background: true }, { timeout: 900000 }).then(operationId),
  chmod: (id: string, root: string, list: { file: string; mode: string }[]) => http.post(`${S(id)}/files/chmod`, { root, files: list }),
  pull: (id: string, body: { url: string; directory: string; filename?: string; use_header?: boolean; foreground?: boolean }) =>
    http.post(`${S(id)}/files/pull`, { ...body, background: true }).then(operationId),
};

// ---------- databases ----------
export const databases = {
  list: (id: string) => http.get<FractalList<Database>>(`${S(id)}/databases`, { include: 'password' }).then((r) => items(r).map(flatDb)),
  create: (id: string, database: string, remote: string) =>
    http.post<FractalItem<Database>>(`${S(id)}/databases`, { database, remote }, { params: { include: 'password' } }).then((r) => flatDb(r.attributes)),
  rotate: (id: string, db: string) => http.post<FractalItem<Database>>(`${S(id)}/databases/${db}/rotate-password`).then((r) => flatDb(r.attributes)),
  remove: (id: string, db: string) => http.delete(`${S(id)}/databases/${db}`),
};
function flatDb(d: any): Database {
  return { ...d, password: d.relationships?.password?.attributes?.password ?? d.password };
}

// ---------- schedules ----------
function flatSchedule(s: any): Schedule {
  return { ...s, tasks: (s.relationships?.tasks?.data || []).map((t: any) => t.attributes) };
}
export interface ScheduleInput {
  name: string;
  minute: string;
  hour: string;
  day_of_month: string;
  month: string;
  day_of_week: string;
  is_active: boolean;
  only_when_online: boolean;
}
export interface TaskInput {
  action: string;
  payload: string;
  time_offset: number;
  continue_on_failure: boolean;
}
export const schedules = {
  list: (id: string) => http.get<FractalList<Schedule>>(`${S(id)}/schedules`, { include: 'tasks' }).then((r) => items(r).map(flatSchedule)),
  get: (id: string, sid: number | string) => http.get<FractalItem<Schedule>>(`${S(id)}/schedules/${sid}`, { include: 'tasks' }).then((r) => flatSchedule(r.attributes)),
  save: (id: string, data: ScheduleInput, sid?: number) =>
    http.post<FractalItem<Schedule>>(`${S(id)}/schedules${sid ? '/' + sid : ''}`, data).then((r) => flatSchedule(r.attributes)),
  remove: (id: string, sid: number) => http.delete(`${S(id)}/schedules/${sid}`),
  execute: (id: string, sid: number) => http.post(`${S(id)}/schedules/${sid}/execute`),
  saveTask: (id: string, sid: number, data: TaskInput, tid?: number) =>
    http.post<FractalItem<Task>>(`${S(id)}/schedules/${sid}/tasks${tid ? '/' + tid : ''}`, data).then((r) => r.attributes),
  removeTask: (id: string, sid: number, tid: number) => http.delete(`${S(id)}/schedules/${sid}/tasks/${tid}`),
};

// ---------- users ----------
export const subusers = {
  list: (id: string) => http.get<FractalList<Subuser>>(`${S(id)}/users`).then(items),
  save: (id: string, email: string, permissions: string[], uuid?: string) =>
    http.post<FractalItem<Subuser>>(`${S(id)}/users${uuid ? '/' + uuid : ''}`, uuid ? { permissions } : { email, permissions }).then((r) => r.attributes),
  remove: (id: string, uuid: string) => http.delete(`${S(id)}/users/${uuid}`),
};
export const getPermissions = () =>
  http.get<{ attributes: { permissions: PermissionMap } }>('/api/client/permissions').then((r) => r.attributes.permissions);

// ---------- backups ----------
/** Long work of the node: how far it is. `total` and `progress` are null while it can't tell. */
export interface NodeWork {
  state: 'running' | 'done' | 'failed';
  stage: string | null;
  bytes: number | null;
  total: number | null;
  progress: number | null;
  error: string | null;
}
export interface BackupWork extends NodeWork {
  id: string;
  kind: 'backup' | 'restore';
  /** the backup's uuid */
  backup: string;
}
export const backups = {
  list: (id: string, page = 1) => http.get<FractalList<Backup>>(`${S(id)}/backups`, { page }).then(paginated),
  /** Empty on a node that can't tell. */
  progress: (id: string) => http.get<FractalList<BackupWork>>(`${S(id)}/backups/progress`).then(items),
  create: (id: string, body: { name?: string; ignored?: string; is_locked?: boolean }) =>
    http.post<FractalItem<Backup>>(`${S(id)}/backups`, body).then((r) => r.attributes),
  download: (id: string, uuid: string) => http.get<FractalItem<{ url: string }>>(`${S(id)}/backups/${uuid}/download`).then((r) => r.attributes.url),
  restore: (id: string, uuid: string, truncate: boolean) => http.post(`${S(id)}/backups/${uuid}/restore`, { truncate }),
  lock: (id: string, uuid: string) => http.post<FractalItem<Backup>>(`${S(id)}/backups/${uuid}/lock`).then((r) => r.attributes),
  remove: (id: string, uuid: string) => http.delete(`${S(id)}/backups/${uuid}`),
};

// ---------- network ----------
export const network = {
  list: (id: string) => http.get<FractalList<Allocation>>(`${S(id)}/network/allocations`).then(items),
  add: (id: string) => http.post<FractalItem<Allocation>>(`${S(id)}/network/allocations`).then((r) => r.attributes),
  notes: (id: string, aid: number, notes: string | null) => http.post<FractalItem<Allocation>>(`${S(id)}/network/allocations/${aid}`, { notes }).then((r) => r.attributes),
  primary: (id: string, aid: number) => http.post<FractalItem<Allocation>>(`${S(id)}/network/allocations/${aid}/primary`).then((r) => r.attributes),
  remove: (id: string, aid: number) => http.delete(`${S(id)}/network/allocations/${aid}`),
};

// ---------- startup / settings ----------
export interface StartupInfo {
  variables: EggVariable[];
  startup_command: string;
  raw_startup_command?: string;
  /** Ribbon only: the egg runs the user's own code. */
  runs_code?: boolean;
  startup_editable?: boolean;
  default_startup_command?: string | null;
  docker_images: Record<string, string>;
}
export const startup = {
  get: (id: string) =>
    http.get<FractalList<EggVariable>>(`${S(id)}/startup`).then(
      (r): StartupInfo => ({
        variables: items(r),
        startup_command: r.meta?.startup_command ?? '',
        raw_startup_command: r.meta?.raw_startup_command,
        runs_code: r.meta?.runs_code,
        startup_editable: r.meta?.startup_editable,
        default_startup_command: r.meta?.default_startup_command,
        docker_images: r.meta?.docker_images || {},
      })
    ),
  setVariable: (id: string, key: string, value: string) =>
    http.put<FractalItem<EggVariable>>(`${S(id)}/startup/variable`, { key, value }).then((r) => ({ variable: r.attributes, startup: r.meta?.startup_command as string | undefined })),
  setCommand: (id: string, startup: string | null) => http.put<{ startup_command: string; raw_startup_command: string }>(`${S(id)}/startup/command`, { startup }),
  setImage: (id: string, docker_image: string) => http.put(`${S(id)}/settings/docker-image`, { docker_image }),
  rename: (id: string, name: string, description?: string) => http.post(`${S(id)}/settings/rename`, { name, description }),
  reinstall: (id: string) => http.post(`${S(id)}/settings/reinstall`),
};

// ---------- activity ----------
export async function activity(scope: { server?: string }, params: { page?: number; event?: string; ip?: string }) {
  const url = scope.server ? `${S(scope.server)}/activity` : '/api/client/account/activity';
  const res = await http.get<FractalList<ActivityLog>>(url, {
    page: params.page,
    include: 'actor',
    sort: '-timestamp',
    'filter[event]': params.event,
    'filter[ip]': params.ip,
  });
  return paginated(res);
}

// ---------- account ----------
export const account = {
  updateEmail: (email: string, password: string) => http.put('/api/client/account/email', { email, password }),
  updatePassword: (current_password: string, password: string, password_confirmation: string) =>
    http.put('/api/client/account/password', { current_password, password, password_confirmation }),
  twoFactorSetup: () => http.get<{ data: { image_url_data: string; secret?: string } }>('/api/client/account/two-factor').then((r) => r.data),
  twoFactorEnable: (code: string, password: string) =>
    http.post<{ object: string; attributes: { tokens: string[] } }>('/api/client/account/two-factor', { code, password }).then((r) => r.attributes.tokens),
  twoFactorDisable: (password: string) => http.post('/api/client/account/two-factor/disable', { password }),
  apiKeys: () => http.get<FractalList<ApiKey>>('/api/client/account/api-keys').then(items),
  createApiKey: (description: string, allowed_ips: string[]) =>
    http.post<FractalItem<ApiKey>>('/api/client/account/api-keys', { description, allowed_ips }).then((r) => ({ key: r.attributes, secret: (r.meta?.secret_token as string) || '' })),
  deleteApiKey: (identifier: string) => http.delete(`/api/client/account/api-keys/${identifier}`),
  sshKeys: () => http.get<FractalList<SshKey>>('/api/client/account/ssh-keys').then(items),
  addSshKey: (name: string, public_key: string) => http.post<FractalItem<SshKey>>('/api/client/account/ssh-keys', { name, public_key }).then((r) => r.attributes),
  removeSshKey: (fingerprint: string) => http.post('/api/client/account/ssh-keys/remove', { fingerprint }),
};
