import { batch, signal } from '@preact/signals';
import { assistant as api, Chat, Level, Message, Overview, Turn } from '@/api/assistant';
import { refreshAll } from './hooks';
import { toast } from './toast';
import { config, user } from './store';

// The chat lives here and not in the drawer, so it goes on while the drawer is
// closed or the page behind it changes.
export const drawer = signal(false);
export const chat = signal<Chat | null>(null);
export const info = signal<Overview | null>(null);
export const infoError = signal<unknown>(null);

export function assistantVisible(): boolean {
  const who = config.value.assistant;
  return !!user.value && (who === 'everyone' || (who === 'admins' && user.value.admin));
}

export async function loadInfo() {
  try {
    const o = await api.overview();
    batch(() => {
      info.value = o;
      infoError.value = null;
    });
  } catch (e) {
    infoError.value = e;
  }
}

export function toggleDrawer(open = !drawer.peek()) {
  drawer.value = open;
  if (open) loadInfo();
}

// ---------- what was picked last ----------
interface Choice {
  connection: string;
  model: string;
  level: Level;
}
const KEY = 'rx-assistant';
function saved(): Partial<Choice> {
  try {
    return JSON.parse(localStorage.getItem(KEY) || '{}');
  } catch {
    return {};
  }
}
export const picked = signal<Partial<Choice>>(saved());
export function pick(c: Partial<Choice>) {
  picked.value = { ...picked.peek(), ...c };
  // Full access is a choice for now, not for every chat to come.
  const { level, ...rest } = picked.value;
  try {
    localStorage.setItem(KEY, JSON.stringify(level === 'full' ? { ...rest, level: saved().level } : picked.value));
  } catch {
    /* private mode */
  }
}

/** The choice, with what isn't available anymore replaced. */
export function choice(o: Overview): Choice | null {
  const p = picked.value;
  const c = o.connections.find((x) => x.id === p.connection) || o.connections[0];
  if (!c) return null;
  const level = p.level && o.levels.includes(p.level) ? p.level : o.levels.includes('ask') ? 'ask' : o.levels[0];
  return { connection: c.id, model: (c.models.find((m) => m.id === p.model) || c.models[0]).id, level };
}

// ---------- following a run ----------
let source: EventSource | null = null;
let pending = { text: '', thought: '' };
let frame = 0;

function flush() {
  if (frame) cancelAnimationFrame(frame);
  frame = 0;
  const c = chat.peek();
  const last = c?.turns[c.turns.length - 1];
  const p = pending;
  pending = { text: '', thought: '' };
  if (!c || last?.role !== 'assistant' || !(p.text || p.thought)) return;
  chat.value = { ...c, turns: [...c.turns.slice(0, -1), { ...last, text: last.text + p.text, thought: last.thought + p.thought }] };
}

export function unfollow() {
  source?.close();
  source = null;
  if (frame) cancelAnimationFrame(frame);
  frame = 0;
  pending = { text: '', thought: '' };
}

function follow(id: string) {
  unfollow();
  const es = (source = new EventSource(api.events(id), { withCredentials: true }));
  let failures = 0;
  es.onmessage = (ev) => {
    if (es !== source) return;
    failures = 0;
    const m = JSON.parse(ev.data);
    if (m.t === 'text' || m.t === 'thought') {
      pending[m.t as 'text' | 'thought'] += m.d;
      // A background tab gets no frames.
      frame ||= requestAnimationFrame(flush);
      return;
    }
    if (m.t === 'turn') {
      // What it says is complete; what was on its way is in it.
      if (frame) cancelAnimationFrame(frame);
      frame = 0;
      pending = { text: '', thought: '' };
      const c = chat.peek();
      if (!c || !m.turn) return;
      const before = c.turns[m.at];
      const turns = [...c.turns.slice(0, m.at), m.turn as Turn];
      chat.value = { ...c, turns };
      if (changed(before, m.turn)) refreshAll(true);
      return;
    }
    unfollowIf(m.t === 'end');
    chat.value = m.chat;
  };
  es.onerror = () => {
    // The browser connects again by itself and gets the chat as it is then.
    if (es === source && ++failures > 8) {
      unfollow();
      const c = chat.peek();
      if (c) chat.value = { ...c, running: false };
      toast('Lost the connection to the assistant. Open the chat again to see how it went.', 'danger');
    }
  };
}
function unfollowIf(end: boolean) {
  if (end) unfollow();
  else pending = { text: '', thought: '' };
}

/** Something on the server is different now, so the page behind should show it. */
function changed(before: Turn | undefined, now: Turn): boolean {
  if (now.role !== 'assistant') return false;
  const was = before?.role === 'assistant' ? before.tools : [];
  return now.tools.some((t) => t.status === 'done' && t.risk !== 'read' && was.find((x) => x.id === t.id)?.status !== 'done');
}

function take(c: Chat) {
  chat.value = c;
  if (c.running) follow(c.id);
}

export async function openChat(id: string) {
  unfollow();
  take(await api.chat(id));
}

export function newChat() {
  unfollow();
  chat.value = null;
}

export async function send(m: Message) {
  const c = chat.peek();
  take(c ? await api.send(c.id, m) : await api.create(m));
}

/** Starts a new chat with this, as if the person had written it. False when they have no AI account yet: the drawer shows how to get one. */
export async function ask(m: Pick<Message, 'text' | 'server' | 'problem'>): Promise<boolean> {
  drawer.value = true;
  await loadInfo();
  const c = info.peek() && choice(info.peek()!);
  if (!c) return false;
  newChat();
  await send({ ...c, ...m });
  return true;
}

export async function decide(tool: string, allow: boolean) {
  const c = chat.peek();
  if (!c) return;
  const next = await api.decide(c.id, tool, allow);
  if (chat.peek()?.id === c.id) take(next);
}

export async function stop() {
  const c = chat.peek();
  if (c) await api.stop(c.id);
}

export async function removeChat(id: string) {
  await api.remove(id);
  if (chat.peek()?.id === id) newChat();
}
