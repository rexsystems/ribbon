import { ComponentChildren } from 'preact';
import { Link } from 'wouter-preact';
import { Archive, Blocks, CalendarClock, Clock, Database, HardDrive, Network, Power, Server as ServerIcon, Terminal, Users } from 'lucide-preact';
import { Server } from '@/api/client';
import { ago, bytes, cls, dateTime, mb, pct, plural } from '@/lib/format';
import { Live, Sort, Totals } from '@/lib/serverlist';
import { CopyText, Meter } from '@/components/ui';
import { primaryAddress } from '@/components/CommandPalette';
import { ServerStatus, stateKind } from '@/components/status';

const MB = 1024 * 1024;
export const isOn = (l?: Live) => !!l && l.state !== null && l.state !== 'offline';
/** Nothing runs on it now, whatever its last state was. */
export const isBlocked = (s: Server) => s.is_suspended || !!s.status || s.is_transferring;

export function shortUptime(ms: number): string {
  const m = Math.floor(ms / 60000);
  if (m < 60) return `${Math.max(1, m)} min`;
  const h = Math.floor(m / 60);
  return h < 24 ? `${h}h ${m % 60}m` : `${Math.floor(h / 24)}d ${h % 24}h`;
}

// ---------- pieces ----------
function gameIcon(game: string) {
  const g = game.toLowerCase();
  if (/velocity|bungee|waterfall|lilac|proxy/.test(g)) return Network;
  if (/mongo|maria|mysql|postgres|redis/.test(g)) return Database;
  if (/node\.?js|python|\bjava\b|\bbot\b|generic/.test(g)) return Terminal;
  if (/paper|forge|fabric|minecraft|vanilla|purpur|folia|spigot|sponge|bedrock|quilt|pocketmine/.test(g)) return Blocks;
  return ServerIcon;
}

/** The server's own icon where it has one, otherwise one for its kind, with its state in the corner. */
export function Tile({ s, live, size }: { s: Server; live?: Live; size?: 'sm' | 'lg' }) {
  const Icon = gameIcon(live?.game || '');
  const kind = isBlocked(s) ? 'warn' : stateKind(live?.state);
  return (
    <span class={cls('sv-tile', size, kind && `is-${kind}`)} aria-hidden="true">
      {live?.icon ? <img src={live.icon} alt="" /> : <Icon />}
    </span>
  );
}

export function Status({ s, live }: { s: Server; live?: Live }) {
  return live || isBlocked(s) ? <ServerStatus status={s.status} state={live?.state} suspended={s.is_suspended} transferring={s.is_transferring} /> : <span class="skeleton sv-status-wait" />;
}

/** Game and address; the address goes to a line of its own when both don't fit. */
export function Sub({ s, live, children }: { s: Server; live?: Live; children?: ComponentChildren }) {
  const address = primaryAddress(s);
  return (
    <div class="srv-sub sv-sub">
      {live ? <span class="sv-game truncate">{live.game}{live.version ? ` ${live.version}` : ''}</span> : null}
      {address ? <CopyText text={address} /> : null}
      {children}
    </div>
  );
}

function Plot({ values, max, color, points }: { values: number[]; max: number; color: string; points: number }) {
  const W = 300;
  const H = 60;
  const v = values.slice(-points);
  const top = max > 0 ? Math.max(max, ...v) : Math.max(1e-9, ...v) * 1.25;
  const x = (i: number) => W - (v.length - 1 - i) * (W / (points - 1));
  const line = v.map((n, i) => `${i ? 'L' : 'M'}${x(i).toFixed(1)},${(H - 1.5 - (Math.max(0, n) / top) * (H - 5)).toFixed(1)}`).join('');
  return (
    <svg class="sv-plot" viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" aria-hidden="true" style={{ color }}>
      {v.length > 1 ? (
        <>
          <path d={`${line}L${W},${H}L${x(0).toFixed(1)},${H}Z`} fill="currentColor" opacity="0.14" />
          <path d={line} fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round" vector-effect="non-scaling-stroke" />
        </>
      ) : null}
    </svg>
  );
}

function Usage({ s, live, kind }: { s: Server; live: Live; kind: 'cpu' | 'memory' }) {
  const cpu = kind === 'cpu';
  const max = cpu ? s.limits.cpu : s.limits.memory * MB;
  const values = [...(live.history[kind] || []), live[kind]];
  const minutes = Math.min(60, Math.round(((values.length - 1) * live.every) / 60));
  return (
    <div class="sv-usage" title={minutes ? `The last ${minutes === 60 ? 'hour' : plural(minutes, 'minute')}` : undefined}>
      <div class="sv-usage-head">
        <span class="srv-stat-label">{cpu ? 'CPU' : 'Memory'}</span>
        <span class="srv-num tabular">
          {cpu ? pct(live.cpu, live.cpu < 10 ? 1 : 0) : bytes(live.memory)}
          <span class="faint"> / {cpu ? (max ? `${max}%` : '∞') : mb(s.limits.memory, '∞')}</span>
        </span>
      </div>
      <Plot values={values} max={max} color={cpu ? 'var(--accent)' : 'var(--chart-2)'} points={3600 / live.every + 1} />
    </div>
  );
}

interface Fact {
  icon: any;
  label: string;
  value: string;
  title?: string;
}
/** The first `n` that apply; what this person may not see leaves its place to the next. Sorted by disk use, that is first. */
function facts(s: Server, live: Live, n: number, sort?: Sort): Fact[] {
  const on = isOn(live);
  const { players: p, backup, next } = live;
  const out: (Fact | false | null | undefined)[] = [
    on && p && { icon: Users, label: 'Players', value: `${p.online} of ${p.max}`, title: p.names.join(', ') },
    on && live.uptime > 0 && { icon: Clock, label: 'Up for', value: shortUptime(live.uptime) },
    backup !== undefined && { icon: Archive, label: 'Last backup', value: backup ? ago(backup) : 'None yet', title: backup ? dateTime(backup) : undefined },
    next && { icon: CalendarClock, label: next.name, value: ago(next.at), title: `${next.name}, ${dateTime(next.at)}` },
    // Rows have no room for the limit.
    { icon: HardDrive, label: 'Disk', value: s.limits.disk && n > 3 ? `${bytes(live.disk)} / ${mb(s.limits.disk)}` : bytes(live.disk), title: s.limits.disk ? `of ${mb(s.limits.disk)}` : undefined },
    { icon: ServerIcon, label: 'Node', value: s.node },
    next === null && { icon: CalendarClock, label: 'Next schedule', value: 'None' },
  ];
  const list = out.filter((x): x is Fact => !!x);
  if (sort === 'disk') list.sort((a, b) => +(b.icon === HardDrive) - +(a.icon === HardDrive));
  return list.slice(0, n);
}

const POWERED: Record<string, string> = { start: 'Started', stop: 'Stopped', restart: 'Restarted', kill: 'Killed' };
export const lastPower = (p: NonNullable<Live['power']>) => `${POWERED[p.event] ?? 'Started'}${p.by ? ` by ${p.by}` : ''}`;

function idleText(s: Server, live: Live): [string, string] {
  if (s.is_suspended || s.status === 'suspended') return ['Suspended', 'An admin has to unsuspend it before it can run.'];
  if (s.is_transferring) return ['Moving to another node', 'It can run again when the transfer is done.'];
  if (s.status === 'installing') return ['Installing', 'It can start when the install script is done.'];
  if (s.status === 'restoring_backup') return ['Restoring a backup', 'It can start when the files are back.'];
  if (s.status) return ['The install didn’t finish', 'Open the server to see why or to install it again.'];
  if (live.state === null) return ['The node doesn’t answer', `Nothing is known about it until ${s.node} is back.`];
  const p = live.power;
  if (!p) return ['Not running', 'Open the server to start it.'];
  const text = `${lastPower(p)} ${ago(p.at)}`;
  return ['Not running', p.event === 'stop' || p.event === 'kill' ? text : `Last ${text[0].toLowerCase()}${text.slice(1)}`];
}

/** In place of graphs that would be flat zeros. */
function Idle({ s, live }: { s: Server; live: Live }) {
  const [title, text] = idleText(s, live);
  return (
    <div class="sv-idle">
      <Power aria-hidden="true" />
      <div>
        <strong>{title}</strong>
        <span>{text}</span>
      </div>
    </div>
  );
}

/** The graphs, or why there is nothing to draw. */
export function Body({ s, live }: { s: Server; live?: Live }) {
  if (!live) return <div class="sv-body"><div class="skeleton sv-body-wait" /></div>;
  return (
    <div class="sv-body">
      {isOn(live) && !isBlocked(s) ? (
        <>
          <Usage s={s} live={live} kind="cpu" />
          <Usage s={s} live={live} kind="memory" />
        </>
      ) : (
        <Idle s={s} live={live} />
      )}
    </div>
  );
}

export function Facts({ s, live, n, sort }: { s: Server; live?: Live; n: number; sort?: Sort }) {
  return (
    <div class="sv-facts">
      {live
        ? facts(s, live, n, sort).map((f, i) => (
            <div class="sv-fact" key={i} title={f.title}>
              <f.icon aria-hidden="true" />
              <span class="sv-fact-label truncate">{f.label}</span>
              <span class="sv-fact-value truncate">{f.value}</span>
            </div>
          ))
        : null}
    </div>
  );
}

// ---------- a server as a card ----------
export function ServerCard({ s, live, sort }: { s: Server; live?: Live; sort?: Sort }) {
  return (
    <Link href={`/server/${s.identifier}`} class="panel sv-card">
      <div class="sv-card-in">
        <div class="sv-head">
          <Tile s={s} live={live} />
          <div class="srv-main">
            <div class="srv-name truncate">{s.name}</div>
            <Sub s={s} live={live} />
          </div>
          <Status s={s} live={live} />
        </div>
        <Body s={s} live={live} />
        <Facts s={s} live={live} n={4} sort={sort} />
      </div>
    </Link>
  );
}

// ---------- the numbers above the list ----------
export function Summary({ total }: { total: Totals }) {
  const { servers, running, unknown, next } = total;
  const stopped = servers - running - unknown;
  const cell = (label: string, value: ComponentChildren, sub: ComponentChildren, title?: string) => (
    <div class="sv-sum-cell" title={title}>
      <span class="srv-stat-label">{label}</span>
      <b class="tabular truncate">{value}</b>
      <span class="sv-sum-sub truncate">{sub}</span>
    </div>
  );
  return (
    <div class="panel sv-sum">
      {cell(
        'Running',
        <>
          {running}
          <span class="faint"> of {servers}</span>
        </>,
        [stopped && `${stopped} stopped`, unknown && `${unknown} on nodes that don’t answer`].filter(Boolean).join(', ') || 'Everything is up'
      )}
      {total.players_on ? cell('Players online', total.players, `on ${plural(total.players_on, 'server')}`) : null}
      {cell('CPU', pct(total.cpu, 0), '100% is one core')}
      {cell('Memory', bytes(total.memory), total.memory_limit ? <Meter value={total.memory} max={total.memory_limit} /> : 'in use', total.memory_limit ? `of ${bytes(total.memory_limit)}` : undefined)}
      {next ? cell('Coming up', ago(next.at), [next.name, next.server].filter(Boolean).join(', '), dateTime(next.at)) : null}
    </div>
  );
}
