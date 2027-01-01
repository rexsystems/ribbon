import { http } from '@/lib/http';

export type Level = 'look' | 'ask' | 'edit' | 'full';
export type Provider = 'anthropic' | 'openai' | 'chatgpt' | 'openrouter' | 'gemini' | 'mistral' | 'groq' | 'deepseek' | 'xai' | 'custom';
export interface Model {
  id: string;
  name: string;
}
export interface Connection {
  id: string;
  provider: Provider;
  name: string;
  shared: boolean;
  own: boolean;
  models: Model[];
}
export interface Overview {
  levels: Level[];
  connections: Connection[];
  can_connect: boolean;
  can_share: boolean;
  chatgpt: boolean;
  /** the panel's address for other AI apps, null while that is off */
  mcp: string | null;
}
export interface ToolCall {
  id: string;
  name: string;
  input: Record<string, any>;
  status: 'asking' | 'queued' | 'running' | 'done' | 'failed' | 'denied';
  title: string;
  server: string | null;
  risk: 'read' | 'change' | 'danger';
  output: string;
}
export type Turn = { role: 'user'; text: string } | { role: 'assistant'; text: string; thought: string; error: string | null; model: string; tools: ToolCall[] };
export interface Chat {
  id: string;
  title: string;
  level: Level;
  connection: string;
  model: string;
  running: boolean;
  turns: Turn[];
}
export interface ChatInfo {
  id: string;
  title: string;
  updated_at: string;
  running: boolean;
}
export interface Message {
  text: string;
  connection: string;
  model: string;
  level: Level;
  server: string | null;
  /** the id of a problem on that server, sent by its button */
  problem?: string;
}
/** A crash, or an error in the console of one of the person's servers. */
export interface Problem {
  id: string;
  server: string;
  name: string;
  kind: 'crash' | 'error';
  at: string;
  title: string;
  more: number;
}
export interface NewConnection {
  provider: Provider;
  key: string;
  url?: string;
  name?: string;
  shared?: boolean;
  models?: Model[];
}

const C = '/api/client/assistant';
export const assistant = {
  overview: () => http.get<Overview>(C),
  problems: () => http.get<{ data: Problem[] }>(`${C}/problems`).then((r) => r.data),
  chats: () => http.get<{ data: ChatInfo[] }>(`${C}/chats`).then((r) => r.data),
  chat: (id: string) => http.get<Chat>(`${C}/chats/${id}`),
  create: (m: Message) => http.post<Chat>(`${C}/chats`, m),
  send: (id: string, m: Message) => http.post<Chat>(`${C}/chats/${id}/messages`, m),
  decide: (id: string, tool: string, allow: boolean) => http.post<Chat>(`${C}/chats/${id}/decide`, { tool, allow }),
  stop: (id: string) => http.post(`${C}/chats/${id}/stop`),
  remove: (id: string) => http.delete(`${C}/chats/${id}`),
  events: (id: string) => `${C}/chats/${id}/events`,

  check: (c: NewConnection) => http.post<{ models: Model[] }>(`${C}/connections/check`, c).then((r) => r.models),
  connect: (c: NewConnection) => http.post<Connection>(`${C}/connections`, c),
  models: (id: string) => http.get<{ models: Model[] }>(`${C}/connections/${id}/models`).then((r) => r.models),
  update: (id: string, body: { models?: Model[]; shared?: boolean; name?: string }) => http.patch<Connection>(`${C}/connections/${id}`, body),
  disconnect: (id: string) => http.delete(`${C}/connections/${id}`),
  chatgptBegin: () => http.post<{ url: string }>(`${C}/chatgpt/begin`).then((r) => r.url),
  chatgptFinish: (address: string) => http.post<Connection>(`${C}/chatgpt/finish`, { address }, { timeout: 60000 }),
};

export interface Settings {
  enabled: boolean;
  everyone: boolean;
  own: boolean;
  chatgpt_everyone: boolean;
  mcp: boolean;
  notify: boolean;
  level_users: Level;
  level_admins: Level;
  groups: string[];
  daily: number;
  choices: { id: string; name: string; description: string }[];
}
const A = '/api/application/assistant';
export const adminAssistant = {
  get: () => http.get<Settings>(A),
  update: (body: Partial<Settings>) => http.patch<Settings>(A, body),
};
