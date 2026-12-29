import { signal, Signal } from '@preact/signals';
import { getWebsocket } from '@/api/client';

export interface Stats {
  memory_bytes: number;
  memory_limit_bytes: number;
  cpu_absolute: number;
  network: { rx_bytes: number; tx_bytes: number };
  disk_bytes: number;
  uptime: number;
  state: string;
}

type Handler = (...args: string[]) => void;

const MAX_LINES = 1500;

/**
 * One websocket per open server, shared by every server page (console, files, backups...).
 * Protocol is the Wings one: JSON frames { event, args }.
 */
export class ServerSocket {
  readonly id: string;
  connected: Signal<boolean> = signal(false);
  connecting: Signal<boolean> = signal(true);
  state: Signal<string | null> = signal(null);
  stats: Signal<Stats | null> = signal(null);
  error: Signal<string | null> = signal(null);
  /** console lines since the last (re)authentication, replayed when the console mounts */
  lines: string[] = [];
  private ws: WebSocket | null = null;
  private handlers = new Map<string, Set<Handler>>();
  private closed = false;
  private retry = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(id: string) {
    this.id = id;
    this.open();
  }

  on(event: string, fn: Handler): () => void {
    let set = this.handlers.get(event);
    if (!set) this.handlers.set(event, (set = new Set()));
    set.add(fn);
    return () => set!.delete(fn);
  }

  private emit(event: string, args: string[]) {
    this.handlers.get(event)?.forEach((fn) => fn(...args));
    this.handlers.get('*')?.forEach((fn) => fn(event, ...args));
  }

  send(event: string, args?: string | string[] | null) {
    if (this.ws?.readyState !== WebSocket.OPEN) return false;
    this.ws.send(JSON.stringify({ event, args: args === undefined || args === null ? [] : Array.isArray(args) ? args : [args] }));
    return true;
  }

  private async authenticate() {
    try {
      const { token } = await getWebsocket(this.id);
      this.send('auth', token);
    } catch (e: any) {
      this.error.value = e?.message || 'Could not get a console token.';
    }
  }

  private async open() {
    if (this.closed) return;
    this.connecting.value = true;
    let data: { token: string; socket: string };
    try {
      data = await getWebsocket(this.id);
    } catch (e: any) {
      this.error.value = e?.message || 'Could not get a console token.';
      this.connecting.value = false;
      // 4xx (e.g. suspended, no permission) won't fix itself quickly; retry slowly.
      this.schedule(e?.status >= 400 && e?.status < 500 ? 30000 : undefined);
      return;
    }
    if (this.closed) return;
    let ws: WebSocket;
    try {
      ws = new WebSocket(data.socket);
    } catch {
      this.error.value = 'Invalid websocket address for this node.';
      this.connecting.value = false;
      this.schedule();
      return;
    }
    this.ws = ws;
    ws.onopen = () => {
      this.retry = 0;
      ws.send(JSON.stringify({ event: 'auth', args: [data.token] }));
    };
    ws.onmessage = (ev) => {
      let msg: { event: string; args?: string[] };
      try {
        msg = JSON.parse(ev.data);
      } catch {
        return;
      }
      this.handle(msg.event, msg.args || []);
    };
    ws.onclose = () => {
      if (this.ws !== ws) return;
      this.connected.value = false;
      this.connecting.value = false;
      this.ws = null;
      if (!this.closed) this.schedule();
    };
    ws.onerror = () => {
      if (!this.connected.peek()) this.error.value = 'Could not connect to the node. It may be offline or blocked by your network.';
    };
  }

  private schedule(ms?: number) {
    if (this.closed) return;
    if (this.timer) clearTimeout(this.timer);
    const delay = ms ?? Math.min(30000, 1000 * 2 ** this.retry++);
    this.timer = setTimeout(() => this.open(), delay);
  }

  private handle(event: string, args: string[]) {
    switch (event) {
      case 'auth success':
        this.connected.value = true;
        this.connecting.value = false;
        this.error.value = null;
        this.lines = [];
        this.emit('reset', []);
        this.send('send logs');
        this.send('send stats');
        break;
      case 'status':
        this.state.value = args[0] || null;
        break;
      case 'stats':
        try {
          const s = JSON.parse(args[0]) as Stats;
          // A daemon's disk count can dip below zero for a moment (stock Wings too).
          if (typeof s.disk_bytes === 'number' && s.disk_bytes < 0) s.disk_bytes = 0;
          this.stats.value = s;
          if (s.state) this.state.value = s.state;
        } catch {
          /* ignore */
        }
        break;
      case 'console output':
      case 'install output':
      case 'transfer logs':
        for (const l of args) this.push(event === 'console output' ? l : `\x1b[2m${l}\x1b[0m`);
        break;
      case 'daemon message':
        for (const l of args) this.push(`\x1b[1;33m[${'daemon'}]\x1b[0m ${l}`);
        break;
      case 'daemon error':
        for (const l of args) this.push(`\x1b[1;31m[daemon]\x1b[0m ${l}`);
        break;
      case 'token expiring':
        this.authenticate();
        break;
      case 'token expired':
      case 'jwt error':
        if (event === 'jwt error') this.error.value = args[0] || 'Console authentication failed.';
        this.ws?.close();
        break;
    }
    this.emit(event, args);
  }

  private push(line: string) {
    this.lines.push(line);
    if (this.lines.length > MAX_LINES) this.lines.splice(0, this.lines.length - MAX_LINES);
  }

  power(signal: 'start' | 'stop' | 'restart' | 'kill') {
    return this.send('set state', signal);
  }

  command(cmd: string) {
    return this.send('send command', cmd);
  }

  close() {
    this.closed = true;
    if (this.timer) clearTimeout(this.timer);
    this.ws?.close();
    this.ws = null;
    this.handlers.clear();
  }
}
