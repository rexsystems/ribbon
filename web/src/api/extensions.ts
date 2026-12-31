import { http } from '@/lib/http';

export type SourceId = 'fetch' | 'modrinth';
export const SOURCE_NAMES: Record<SourceId, string> = { fetch: 'Fetch', modrinth: 'Modrinth' };

// ---------- admin ----------
export interface Extension {
  id: 'content' | 'modpacks' | 'versions' | 'properties' | 'players' | 'assistant';
  name: string;
  description: string;
  enabled: boolean;
  sources?: Record<SourceId, boolean>;
}
const ADMIN = '/api/application/extensions';
export const adminExtensions = {
  list: () => http.get<{ data: Extension[] }>(ADMIN).then((r) => r.data),
  update: (id: string, body: { enabled?: boolean; sources?: Partial<Record<SourceId, boolean>> }) => http.patch<{ data: Extension[] }>(`${ADMIN}/${id}`, body).then((r) => r.data),
};

// ---------- a server ----------
export interface ServerInfo {
  software: string;
  software_label: string;
  proxy: boolean;
  content: 'plugin' | 'mod' | null;
  loaders: string[];
  game_version: string | null;
  build: string | null;
  game_versions: string[];
  sources: { content: SourceId[]; modpacks: SourceId[] };
}
export interface Job {
  id: string;
  kind: 'content' | 'modpack' | 'version';
  title: string;
  status: 'running' | 'done' | 'failed' | 'cancelled';
  step: string;
  done: number;
  total: number;
  error: string | null;
  notes: string[];
  cancellable: boolean;
}
export interface Project {
  id: string;
  slug: string;
  type: string;
  title: string;
  summary: string;
  author: string;
  downloads: number;
  follows: number;
  has_icon: boolean;
  categories: string[];
  loaders: string[];
  updated_at: string;
  license: string;
  side: 'client' | 'server' | 'both' | 'either' | null;
  ai: 'assisted' | 'generated' | null;
  requires_external: boolean;
  url: string;
}
export interface Dependency {
  /** null when it isn't on a source this panel uses */
  source: SourceId | null;
  project_id: string | null;
  version_id: string | null;
  name: string | null;
  required: boolean;
  /** the author's link to a page outside the source */
  link: string | null;
}
export interface Version {
  id: string;
  project_id: string;
  number: string;
  channel: 'release' | 'beta' | 'alpha';
  loaders: string[];
  game_versions: string[];
  published_at: string;
  downloads: number;
  file: { name: string; size: number } | null;
  dependencies: Dependency[];
  /** only for plugins and mods */
  fits?: boolean;
}
export interface Versions {
  data: Version[];
  meta: { recommended: string | null };
}
export interface SearchParams {
  source: SourceId;
  q: string;
  type?: string;
  loader: string;
  version: string;
  sort: string;
  page: number;
}
export interface SearchResult {
  data: Project[];
  meta: { total: number; page: number; pages: number };
}
export interface InstalledFile {
  folder: string;
  file: string;
  size: number;
  modified_at: string;
  loaded: boolean;
}
export interface KnownFile {
  folder: string;
  file: string;
  source: SourceId;
  project: string;
  title: string;
  version: string;
  version_id: string;
  update: { id: string; number: string; channel: string } | null;
}
export interface Java {
  minimum: number | null;
  current: number | null;
  fits: boolean;
  switch_to: number | null;
  can_switch: boolean;
}
export interface PackPreview {
  name: string;
  version: string;
  game_version: string | null;
  loader: { id: string; label: string; version: string } | null;
  loader_plan: 'ready' | 'install' | 'manual';
  loader_hint: string | null;
  java: Java | null;
  server: { label: string; game_version: string | null };
  files: number;
  optional_files: string[];
  client_only: number;
  overrides: number;
  size: number;
  replaced: string[];
  replaced_total: number;
  existing_mods: number;
}
export interface VersionInfo {
  current: { id: string; software: string; version: string | null; build: string | null; jar: string | null; java: number | null; proxy: boolean };
  /** changes_egg: another proxy, so the server gets its egg; locked: only an administrator may do that */
  software: { id: string; name: string; description: string; changes_egg?: boolean; locked?: boolean }[];
}
type Change = { from: string; to: string };
/** What going to another proxy changes on the server. */
export interface ProxySwitch {
  allowed: boolean;
  adds_egg: boolean;
  egg: Change;
  image: Change;
  startup: Change;
  file: string;
}
export interface Build {
  id: string;
  channel: string;
  time?: string;
  note?: string;
}
export interface Player {
  uuid: string;
  name: string;
}
export interface Ban extends Partial<Player> {
  ip?: string;
  reason: string | null;
  created: string | null;
  expires: string | null;
  source: string | null;
}
export interface Players {
  state: string;
  online: { count: number; max: number; players: Player[] } | null;
  whitelist_enabled: boolean;
  online_mode: boolean;
  whitelist: Player[];
  ops: (Player & { level: number })[];
  bans: Ban[];
  ip_bans: Ban[];
  known: Player[];
}

const S = (id: string) => `/api/client/servers/${id}/extensions`;
const enc = encodeURIComponent;
type JobReply = { job: Job };

export const ext = {
  info: (id: string) => http.get<ServerInfo>(S(id)),
  job: (id: string) => http.get<{ job: Job | null }>(`${S(id)}/job`).then((r) => r.job),
  cancelJob: (id: string) => http.delete(`${S(id)}/job`),

  search: (id: string, kind: 'content' | 'modpacks', p: SearchParams, signal?: AbortSignal) => http.get<SearchResult>(`${S(id)}/${kind}/search`, { ...p }, { signal }),
  project: (id: string, kind: 'content' | 'modpacks', source: SourceId, project: string) => http.get<{ project: Project; body: string }>(`${S(id)}/${kind}/${source}/${enc(project)}`),
  versions: (id: string, kind: 'content' | 'modpacks', source: SourceId, project: string) => http.get<Versions>(`${S(id)}/${kind}/${source}/${enc(project)}/versions`),

  installed: (id: string) => http.get<{ data: InstalledFile[] }>(`${S(id)}/content/installed`).then((r) => r.data),
  updates: (id: string) => http.get<{ data: KnownFile[]; meta: { unavailable: string[] } }>(`${S(id)}/content/updates`, undefined, { timeout: 180000 }),
  remove: (id: string, folder: string, file: string) => http.delete(`${S(id)}/content/installed`, { folder, file }),
  install: (id: string, items: { source: SourceId; version: string; replaces?: string }[], dependencies: boolean) => http.post<JobReply>(`${S(id)}/content/install`, { items, dependencies }, { timeout: 90000 }).then((r) => r.job),

  packPreview: (id: string, source: SourceId, project: string, version: string) => http.get<PackPreview>(`${S(id)}/modpacks/${source}/${enc(project)}/versions/${enc(version)}/preview`, undefined, { timeout: 300000 }),
  packInstall: (id: string, body: { source: SourceId; version: string; clean_mods: boolean; optional: boolean; loader: boolean; switch_java: boolean }) => http.post<JobReply>(`${S(id)}/modpacks/install`, body, { timeout: 300000 }).then((r) => r.job),

  software: (id: string) => http.get<VersionInfo>(`${S(id)}/versions`),
  softwareVersions: (id: string, software: string) => http.get<{ data: { id: string; stable: boolean }[] }>(`${S(id)}/versions/${software}`).then((r) => r.data),
  builds: (id: string, software: string, version: string) => http.get<{ builds: Build[]; java: Java; switch?: ProxySwitch }>(`${S(id)}/versions/${software}/${enc(version)}`),
  changeVersion: (id: string, body: { software: string; version: string; build?: string; switch_java: boolean }) => http.post<JobReply>(`${S(id)}/versions`, body).then((r) => r.job),

  properties: (id: string) => http.get<{ exists: boolean; entries: { key: string; value: string }[]; managed: string[] }>(`${S(id)}/properties`),
  saveProperties: (id: string, values: Record<string, string>) => http.post(`${S(id)}/properties`, { values }),

  players: (id: string) => http.get<Players>(`${S(id)}/players`),
  playerAction: (id: string, action: string, name?: string, reason?: string) => http.post(`${S(id)}/players`, { action, name, reason }),
};
