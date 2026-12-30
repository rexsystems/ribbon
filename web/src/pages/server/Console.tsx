import { useEffect, useRef, useState } from 'preact/hooks';
import { effect } from '@preact/signals';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { Activity, Play, RotateCw, Square, Zap, Clock, Cpu, MemoryStick, HardDrive, ArrowDownUp, Globe, ChevronRight, ChevronUp, ChevronDown, Download, Search, X } from 'lucide-preact';
import { useServer } from './context';
import { EulaPrompt } from './EulaPrompt';
import { AppPanel } from './AppPanel';
import { getResources } from '@/api/client';
import { theme } from '@/lib/store';
import { isColor, look, textOn } from '@/lib/look';
import { useTitle } from '@/lib/hooks';
import { toast } from '@/lib/toast';
import { bytes, ipPort, mb, pct, uptime } from '@/lib/format';
import { Alert, Button, CopyText, Meter, PageHead } from '@/components/ui';
import { ServerStatus } from '@/components/status';
import { AreaChart } from '@/components/Chart';
import { Tween } from '@/lib/motion';
import { consoleText, saveText, show } from '@/lib/termsearch';

const POINTS = 60;
/** The console is output only: commands are typed in the field below it. */
const HIDE_CURSOR = '\x1b[?25l';

function termTheme(host: Element) {
  const css = getComputedStyle(host);
  const v = (n: string) => css.getPropertyValue(n).trim();
  const bg = v('--term-bg');
  // The console can have colors of its own, dark ones in the light theme too.
  const dark = isColor(bg) ? textOn(bg) === '#ffffff' : theme.value === 'dark';
  return {
    background: bg,
    foreground: v('--term-fg') || v('--text'),
    cursor: v('--text-2'),
    selectionBackground: dark ? 'rgba(240,138,62,0.28)' : 'rgba(204,93,20,0.18)',
    scrollbarSliderBackground: dark ? 'rgba(255,255,255,0.1)' : 'rgba(0,0,0,0.12)',
    scrollbarSliderHoverBackground: dark ? 'rgba(255,255,255,0.18)' : 'rgba(0,0,0,0.2)',
    scrollbarSliderActiveBackground: dark ? 'rgba(255,255,255,0.24)' : 'rgba(0,0,0,0.28)',
    black: dark ? '#1c1f24' : '#2e3338',
    brightBlack: dark ? '#5c6370' : '#7a8088',
    red: dark ? '#e06c75' : '#c83a3a',
    brightRed: dark ? '#f0838b' : '#d94848',
    green: dark ? '#7fc28a' : '#2b8a4a',
    brightGreen: dark ? '#98d4a2' : '#349c57',
    yellow: dark ? '#e5c07b' : '#a8740d',
    brightYellow: dark ? '#f0d197' : '#b98516',
    blue: dark ? '#6fa0f0' : '#2f6bdc',
    brightBlue: dark ? '#8fb6f6' : '#3f7ae6',
    magenta: dark ? '#c492e0' : '#8e44ad',
    brightMagenta: dark ? '#d4aaea' : '#9b59b6',
    cyan: dark ? '#62c0cc' : '#14879a',
    brightCyan: dark ? '#86d2dc' : '#1a97ab',
    white: dark ? '#d0d4da' : '#4a5058',
    brightWhite: dark ? '#f2f4f7' : '#15181d',
  };
}

export default function Console() {
  const { id, data, socket, can } = useServer();
  const s = data.server;
  useTitle(`${s.name} · Console`);
  const host = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const printRef = useRef<((line: string) => void) | null>(null);
  const [cpu, setCpu] = useState<number[]>([]);
  const [mem, setMem] = useState<number[]>([]);
  const [rx, setRx] = useState<number[]>([]);
  const [tx, setTx] = useState<number[]>([]);
  const [initialDisk, setInitialDisk] = useState<number | null>(null);
  const last = useRef<{ rx: number; tx: number } | null>(null);

  // terminal
  useEffect(() => {
    const term = new Terminal({
      fontFamily: getComputedStyle(document.documentElement).getPropertyValue('--mono'),
      fontSize: look.peek().termSize,
      lineHeight: 1.25,
      scrollback: 5000,
      convertEol: true,
      disableStdin: true,
      cursorStyle: 'underline',
      cursorBlink: false,
      cursorInactiveStyle: 'none',
      allowProposedApi: true,
      theme: termTheme(host.current!),
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host.current!);
    termRef.current = term;
    term.write(HIDE_CURSOR);
    const doFit = () => {
      try {
        fit.fit();
      } catch {
        /* hidden */
      }
    };
    doFit();
    const ro = new ResizeObserver(doFit);
    ro.observe(host.current!);

    // The line break goes in front of each line, not after it: an empty last row
    // would hold the text away from the command field.
    let empty = true;
    const print = (raw: string) => {
      const l = rebrand(raw);
      term.write(empty ? l : `\r\n${l}`);
      empty = false;
    };
    const clear = () => {
      term.reset();
      term.write(HIDE_CURSOR);
      empty = true;
    };
    printRef.current = print;
    for (const l of socket.lines) print(l);
    const offs = [
      socket.on('reset', clear),
      socket.on('console output', (...ls) => ls.forEach((l) => print(l))),
      socket.on('install output', (...ls) => ls.forEach((l) => print(`\x1b[2m${l}\x1b[0m`))),
      socket.on('transfer logs', (...ls) => ls.forEach((l) => print(`\x1b[2m${l}\x1b[0m`))),
      socket.on('daemon message', (...ls) => ls.forEach((l) => print(`\x1b[1;33m[daemon]\x1b[0m ${l}`))),
      socket.on('daemon error', (...ls) => ls.forEach((l) => print(`\x1b[1;31m[daemon]\x1b[0m ${l}`))),
      socket.on('install started', () => print('\x1b[1;34m[install]\x1b[0m Installation started')),
      socket.on('install completed', () => print('\x1b[1;34m[install]\x1b[0m Installation completed')),
      socket.on('status', (st) => print(`\x1b[2m[status] Server marked as ${st}\x1b[0m`)),
    ];
    const stopTheme = effect(() => {
      theme.value;
      const size = look.value.termSize;
      // wait for CSS variables of the new theme
      requestAnimationFrame(() => {
        if (!host.current) return;
        term.options.theme = termTheme(host.current);
        if (term.options.fontSize !== size) {
          term.options.fontSize = size;
          doFit();
        }
      });
    });
    return () => {
      offs.forEach((f) => f());
      stopTheme();
      ro.disconnect();
      term.dispose();
    };
  }, [socket]);

  // stats → chart series
  useEffect(() => {
    const push = (arr: number[], v: number) => [...arr.slice(-(POINTS - 1)), v];
    return socket.on('stats', (raw) => {
      try {
        const st = JSON.parse(raw);
        setCpu((a) => push(a, st.cpu_absolute || 0));
        setMem((a) => push(a, st.memory_bytes || 0));
        const n = st.network || { rx_bytes: 0, tx_bytes: 0 };
        if (last.current) {
          setRx((a) => push(a, Math.max(0, n.rx_bytes - last.current!.rx) / 2));
          setTx((a) => push(a, Math.max(0, n.tx_bytes - last.current!.tx) / 2));
        }
        last.current = { rx: n.rx_bytes, tx: n.tx_bytes };
      } catch {
        /* ignore */
      }
    });
  }, [socket]);

  useEffect(() => {
    getResources(id)
      .then((r) => setInitialDisk(r.resources.disk_bytes))
      .catch(() => {});
  }, [id]);

  const state = socket.state.value;
  const stats = socket.stats.value;
  const running = state === 'running' || state === 'starting';
  const alloc = data.allocations.find((a) => a.is_default) || data.allocations[0];
  const memLimit = s.limits.memory ? s.limits.memory * 1024 * 1024 : 0;
  const blocked = s.is_suspended || s.status === 'installing' || s.is_transferring;

  const power = (sig: 'start' | 'stop' | 'restart' | 'kill') => {
    if (!socket.power(sig)) printRef.current?.('\x1b[1;31m[ribbon]\x1b[0m Not connected to the node.');
  };

  return (
    <div class="console-page">
      <EulaPrompt />
      <PageHead
        title={s.name}
        sub={s.description || undefined}
        actions={
          <>
            <div class="btn-group">
              {can('control.start') ? (
                <Button size="sm" disabled={blocked || state !== 'offline'} onClick={() => power('start')}>
                  <Play /> Start
                </Button>
              ) : null}
              {can('control.restart') ? (
                <Button size="sm" disabled={blocked || !state} onClick={() => power('restart')}>
                  <RotateCw /> Restart
                </Button>
              ) : null}
              {can('control.stop') ? (
                state === 'stopping' ? (
                  <Button size="sm" variant="danger" onClick={() => power('kill')} title="Forcefully stop the process">
                    <Zap /> Kill
                  </Button>
                ) : (
                  <Button size="sm" variant="danger" disabled={blocked || !running} onClick={() => power('stop')}>
                    <Square /> Stop
                  </Button>
                )
              ) : null}
            </div>
          </>
        }
      />
      {socket.error.value && !socket.connected.value ? (
        <div class="mb">
          <Alert kind="warn">{socket.error.value} Retrying automatically.</Alert>
        </div>
      ) : null}
      <div class="console-grid">
        <div class="panel term-panel">
          <TermTools term={termRef} name={s.name} />
          <div class="term-host" ref={host} />
          <CommandInput serverId={id} disabled={!can('control.console') || !socket.connected.value || state === 'offline'} onSend={(c) => socket.command(c)} offline={state === 'offline'} />
        </div>
        <div class="panel stat-side">
          <StatRow icon={Activity} label="Status" value={<ServerStatus status={s.status} state={socket.connected.value ? state : null} suspended={s.is_suspended} transferring={s.is_transferring} />} />
          <StatRow icon={Globe} label="Address" value={alloc ? <Address text={ipPort(alloc.ip, alloc.port, alloc.ip_alias)} /> : '—'} />
          <StatRow icon={Clock} label="Uptime" value={running && stats?.uptime ? uptime(stats.uptime) : state === 'offline' ? 'Offline' : '—'} />
          <StatRow icon={Cpu} label="CPU" value={running && stats ? <Tween value={stats.cpu_absolute} format={(n) => pct(n)} /> : '—'} limit={s.limits.cpu ? `${s.limits.cpu}%` : 'Unlimited'} meter={running && stats ? [stats.cpu_absolute, s.limits.cpu || 100] : undefined} />
          <StatRow icon={MemoryStick} label="Memory" value={running && stats ? <Tween value={stats.memory_bytes} format={(n) => bytes(n)} /> : '—'} limit={mb(s.limits.memory)} meter={running && stats && memLimit ? [stats.memory_bytes, memLimit] : undefined} />
          <StatRow icon={HardDrive} label="Disk" value={<Tween value={stats?.disk_bytes ?? initialDisk ?? undefined} format={(n) => bytes(n)} />} limit={mb(s.limits.disk)} meter={s.limits.disk && (stats?.disk_bytes ?? initialDisk) ? [stats?.disk_bytes ?? initialDisk ?? 0, s.limits.disk * 1024 * 1024] : undefined} />
          <StatRow
            icon={ArrowDownUp}
            label="Network"
            value={
              stats ? (
                <>
                  <Tween value={stats.network.rx_bytes} format={(n) => bytes(n)} /> <span class="faint">in</span> · <Tween value={stats.network.tx_bytes} format={(n) => bytes(n)} /> <span class="faint">out</span>
                </>
              ) : (
                '—'
              )
            }
          />
        </div>
      </div>
      <AppPanel />
      <div class="grid-3 mt charts">
        <div class="panel">
          <div class="chart-title">CPU</div>
          <AreaChart series={[{ label: 'CPU', values: cpu, color: 'var(--accent)' }]} max={s.limits.cpu || undefined} format={(n) => pct(n)} />
        </div>
        <div class="panel">
          <div class="chart-title">Memory</div>
          <AreaChart series={[{ label: 'Used', values: mem, color: 'var(--chart-2)' }]} max={memLimit || undefined} format={(n) => bytes(n)} />
        </div>
        <div class="panel">
          <div class="chart-title">Network</div>
          <AreaChart
            series={[
              { label: 'In', values: rx, color: 'var(--accent)' },
              { label: 'Out', values: tx, color: 'var(--chart-2)' },
            ]}
            format={(n) => `${bytes(n)}/s`}
          />
        </div>
      </div>
    </div>
  );
}

/** Search and download, over the corner of the console. */
function TermTools({ term, name }: { term: { current: Terminal | null }; name: string }) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [found, setFound] = useState<{ at: number; of: number } | null>(null);
  const field = useRef<HTMLInputElement>(null);
  const bar = useRef<HTMLDivElement>(null);

  const step = (q: string, how: 'first' | 'older' | 'newer') => {
    const t = term.current;
    if (!t) return;
    if (!q) t.clearSelection();
    setFound(q ? show(t, q, how) : null);
  };
  const close = () => {
    setOpen(false);
    setFound(null);
    term.current?.clearSelection();
    term.current?.scrollToBottom();
  };
  useEffect(() => {
    if (!open) return;
    field.current?.select();
    if (query) step(query, 'first');
  }, [open]);
  // Ctrl+F while the console or its command field has the focus.
  useEffect(() => {
    const panel = bar.current?.closest('.term-panel');
    const onKey = (e: Event) => {
      const k = e as KeyboardEvent;
      if ((k.ctrlKey || k.metaKey) && !k.shiftKey && !k.altKey && k.key.toLowerCase() === 'f') {
        k.preventDefault();
        setOpen(true);
        field.current?.select();
      }
    };
    panel?.addEventListener('keydown', onKey, true);
    return () => panel?.removeEventListener('keydown', onKey, true);
  }, []);
  const save = () => {
    const text = term.current ? consoleText(term.current) : '';
    if (!text) return toast.info('The console is empty.');
    const d = new Date();
    const two = (n: number) => String(n).padStart(2, '0');
    const stamp = `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}-${two(d.getHours())}${two(d.getMinutes())}`;
    const slug = name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '') || 'server';
    saveText(`${slug}-console-${stamp}.log`, text);
  };

  return (
    <div class="term-tools" ref={bar}>
      {open ? (
        <>
          <input
            ref={field}
            class="term-find"
            value={query}
            placeholder="Search the console"
            aria-label="Search the console"
            autoComplete="off"
            spellcheck={false}
            onInput={(e) => {
              const q = (e.target as HTMLInputElement).value;
              setQuery(q);
              step(q, 'first');
            }}
            onKeyDown={(e) => {
              if (e.key === 'Escape') close();
              else if (e.key === 'Enter') step(query, e.shiftKey ? 'newer' : 'older');
              else return;
              e.preventDefault();
            }}
          />
          <span class="xs faint nowrap tabular" aria-live="polite">
            {found ? (found.of ? `${found.at} of ${found.of}` : 'Not found') : ''}
          </span>
          <Button size="sm" variant="ghost" icon aria-label="Older match" title="Older (Enter)" disabled={!found?.of} onClick={() => step(query, 'older')}>
            <ChevronUp />
          </Button>
          <Button size="sm" variant="ghost" icon aria-label="Newer match" title="Newer (Shift+Enter)" disabled={!found?.of} onClick={() => step(query, 'newer')}>
            <ChevronDown />
          </Button>
          <Button size="sm" variant="ghost" icon aria-label="Close search" title="Close (Esc)" onClick={close}>
            <X />
          </Button>
        </>
      ) : (
        <Button size="sm" variant="ghost" icon aria-label="Search the console" title="Search the console (Ctrl+F)" onClick={() => setOpen(true)}>
          <Search />
        </Button>
      )}
      <Button size="sm" variant="ghost" icon aria-label="Download the log" title="Download what is in the console" onClick={save}>
        <Download />
      </Button>
    </div>
  );
}

/** The address on one line: the text shrinks to fit, and only a very long host is cut, never the port. */
function Address({ text }: { text: string }) {
  const port = text.lastIndexOf(':');
  return (
    <div class="stat-address" style={{ '--chars': text.length }}>
      <CopyText text={text}>
        <span class="stat-address-host">{text.slice(0, port)}</span>
        <span>{text.slice(port)}</span>
      </CopyText>
    </div>
  );
}

function StatRow({ icon: Icon, label, value, limit, meter }: { icon: any; label: string; value: any; limit?: string; meter?: [number, number] }) {
  return (
    <div class="stat-row">
      <Icon aria-hidden="true" />
      <div class="grow">
        <div class="stat-label">{label}</div>
        <div class="stat-value tabular">
          {value}
          {limit ? <span class="faint"> / {limit}</span> : null}
        </div>
        {meter ? <Meter value={meter[0]} max={meter[1]} /> : null}
      </div>
    </div>
  );
}

function CommandInput({ serverId, disabled, onSend, offline }: { serverId: string; disabled: boolean; onSend: (c: string) => void; offline: boolean }) {
  const key = `rx-history:${serverId}`;
  const [value, setValue] = useState('');
  const history = useRef<string[]>(JSON.parse(sessionStorage.getItem(key) || '[]'));
  const idx = useRef(-1);
  const onKey = (e: KeyboardEvent) => {
    const h = history.current;
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (!h.length) return;
      idx.current = Math.min(h.length - 1, idx.current + 1);
      setValue(h[idx.current]);
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      idx.current = Math.max(-1, idx.current - 1);
      setValue(idx.current < 0 ? '' : h[idx.current]);
    } else if (e.key === 'Enter') {
      const cmd = value.trim();
      if (!cmd) return;
      onSend(cmd);
      history.current = [cmd, ...h.filter((x) => x !== cmd)].slice(0, 50);
      sessionStorage.setItem(key, JSON.stringify(history.current));
      idx.current = -1;
      setValue('');
    }
  };
  return (
    <div class="cmd">
      <ChevronRight aria-hidden="true" />
      <input
        class="cmd-input"
        value={value}
        onInput={(e) => setValue((e.target as HTMLInputElement).value)}
        onKeyDown={onKey}
        disabled={disabled}
        placeholder={offline ? 'Server is offline' : disabled ? 'Console unavailable' : 'Type a command'}
        aria-label="Console command"
        autoComplete="off"
        spellcheck={false}
      />
    </div>
  );
}

/**
 * The egg images print a `container@pterodactyl~` prompt, and stock Wings
 * names itself in its messages. Shown as Ribbon here only: what the daemon
 * reads (startup and crash detection) is untouched, and so is anything else
 * a game prints.
 */
export function rebrand(line: string): string {
  return line.replace(/container@pterodactyl~/g, 'container@ribbon~').replace(/\[Pterodactyl Daemon\]:/g, '[Ribbon Daemon]:');
}
