import { Server } from '@/api/client';
import { Live, Totals } from '@/lib/serverlist';
import { isOn, Summary } from './cards';
import { ServerItems, ServersView, WithDetails } from './views';

// Made-up servers for the theme studio, so every look has something to show.
const MB = 1024 * 1024;
const at = (minutes: number) => new Date(Date.now() + minutes * 60_000).toISOString();
const wave = (base: number, swing: number, k: number) => Array.from({ length: 60 }, (_, n) => base + swing * (Math.sin((n + k * 9) / 7) + 0.5 * Math.sin((n * (k + 2)) / 4)));

type Sample = [name: string, game: string, version: string | null, memory: number, cpu: number, players: number | null, running: boolean, description: string];
const SAMPLES: Sample[] = [
  ['Survival', 'Paper', '1.21.11', 8192, 300, 12, true, 'The main world'],
  ['Lobby', 'Velocity', null, 1024, 100, 14, true, 'The address players join'],
  ['Discord bot', 'Node.js', null, 512, 100, null, true, ''],
  ['Creative', 'Paper', '1.21.11', 4096, 200, null, false, 'Builds and plugin tests'],
];
const servers = SAMPLES.map(([name, , , memory, cpu, , , description], i) => ({
  identifier: `sample${i}`,
  uuid: `sample${i}`,
  name,
  node: 'node-1',
  description,
  status: null,
  is_suspended: false,
  is_transferring: false,
  limits: { memory, disk: memory * 4, cpu },
  relationships: { allocations: { object: 'list', data: [{ object: 'allocation', attributes: { id: i, ip: '10.0.0.5', ip_alias: 'play.example.com', port: 25565 + i, notes: null, is_default: true } }] } },
})) as unknown as Server[];
const live: Record<string, Live> = Object.fromEntries(
  SAMPLES.map(([, game, version, memory, cpu, players, running], i) => {
    const history = { cpu: wave(cpu * 0.35, cpu * 0.07, i), memory: wave(memory * MB * 0.55, memory * MB * 0.03, i + 3) };
    const l: Live = {
      state: running ? 'running' : 'offline',
      cpu: running ? history.cpu.at(-1)! : 0,
      memory: running ? history.memory.at(-1)! : 0,
      disk: memory * MB * 1.3,
      uptime: running ? 3.6e6 * (7 + i * 31) : 0,
      every: 60,
      history: running ? history : { cpu: [], memory: [] },
      game,
      version,
      players: players === null ? undefined : { online: players, max: 40, names: ['Mara', 'Jonas_K', 'pixelfox', 'Teo'] },
      backup: at(-300 - i * 900),
      next: i % 2 ? null : { name: 'Nightly restart', at: at(190 + i * 60) },
      power: { event: running ? 'restart' : 'stop', by: 'mara', at: at(-200 - i * 300) },
    };
    return [`sample${i}`, l];
  })
);

const running = Object.values(live).filter(isOn);
const sum = (of: (l: Live) => number) => running.reduce((n, l) => n + of(l), 0);
const total: Totals = {
  servers: servers.length,
  running: running.length,
  unknown: 0,
  cpu: sum((l) => l.cpu),
  memory: sum((l) => l.memory),
  memory_limit: servers.reduce((n, s) => n + s.limits.memory * MB, 0),
  players: sum((l) => l.players?.online ?? 0),
  players_on: running.filter((l) => l.players).length,
  next: { name: 'Nightly restart', at: at(190), server: 'Survival' },
};

export function ServersPreview({ view, stats }: { view: ServersView; stats: boolean }) {
  return (
    <div
      aria-label="Server list preview"
      role="group"
      // Its links would leave the studio, and the unpublished changes with it.
      onClickCapture={(e) => {
        if (!(e.target as Element).closest('a')) return;
        e.preventDefault();
        e.stopPropagation();
      }}
    >
      {stats ? <Summary total={total} /> : null}
      <WithDetails on={view === 'details'} items={servers} live={live}>
        {(details) => <ServerItems items={servers} view={view} live={live} few single={false} details={details} />}
      </WithDetails>
    </div>
  );
}
