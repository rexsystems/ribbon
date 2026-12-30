import { signal } from '@preact/signals';
import { listServers, Server } from '@/api/client';
import { http } from './http';
import { user } from './store';

// A light, shared view of "my servers" for the top bar (command palette, switcher, status).
export const serverIndex = signal<Server[] | null>(null);
let indexAt = 0;
let indexing: Promise<void> | null = null;

export function loadServerIndex(force = false): Promise<void> {
  if (indexing) return indexing;
  if (!force && serverIndex.value && Date.now() - indexAt < 60_000) return Promise.resolve();
  indexing = listServers({ per_page: 100, arrange: 'mine' })
    .then((p) => {
      serverIndex.value = p.items;
      indexAt = Date.now();
    })
    .catch(() => {
      if (!serverIndex.value) serverIndex.value = [];
    })
    .finally(() => (indexing = null));
  return indexing;
}

/** Last known power state per server identifier, fed by the dashboard, the console socket and the poller below. */
export const powerStates = signal<Record<string, { state: string; at: number }>>({});
export function notePower(id: string, state: string | null | undefined) {
  if (!state) return;
  const cur = powerStates.peek()[id];
  if (cur && cur.state === state && Date.now() - cur.at < 5000) return;
  powerStates.value = { ...powerStates.peek(), [id]: { state, at: Date.now() } };
}

/** Refresh states that nobody else updated recently, with one request (only while the tab is visible). */
export async function refreshPowerStates() {
  const list = serverIndex.peek();
  if (!list || document.visibilityState !== 'visible') return;
  const now = Date.now();
  const stale = list
    .filter((s) => !s.is_suspended && !s.status && !s.is_transferring)
    .filter((s) => {
      const p = powerStates.peek()[s.identifier];
      return !p || now - p.at > 50_000;
    });
  if (!stale.length) return;
  try {
    const res = await http.get<{ servers: Record<string, { state: string | null }> }>('/api/client/server-list/live', { servers: stale.map((s) => s.identifier).join(',') });
    for (const [id, s] of Object.entries(res.servers)) notePower(id, s.state);
  } catch {
    /* next time */
  }
}

// ---------- node health for admins ----------
export interface NodeHealth {
  total: number;
  online: number;
  checked: boolean;
}
export const nodeHealth = signal<NodeHealth | null>(null);
export async function refreshNodeHealth() {
  if (!user.peek()?.admin || document.visibilityState !== 'visible') return;
  try {
    const res = await http.get<any>('/api/application/nodes', { per_page: 100 });
    const ids: number[] = (res?.data || []).map((d: any) => d.attributes.id);
    const results = await Promise.all(
      ids.map((id) =>
        http
          .get<any>(`/api/application/nodes/${id}/system`, undefined, { timeout: 8000 })
          .then((s) => (s?.attributes ?? s)?.online !== false)
          .catch(() => false)
      )
    );
    nodeHealth.value = { total: ids.length, online: results.filter(Boolean).length, checked: true };
  } catch {
    nodeHealth.value = null;
  }
}

/** The server open in the server area (set by ServerRoutes), for the top bar switcher. */
export const currentServer = signal<{ id: string; name: string } | null>(null);
