import { useEffect, useRef, useState } from 'preact/hooks';
import { signal } from '@preact/signals';
import { Check, CircleAlert, Package, RotateCw, X } from 'lucide-preact';
import { Link } from 'wouter-preact';
import { Dependency, ext, Job, Project, SourceId, SOURCE_NAMES } from '@/api/extensions';
import { setPower } from '@/api/client';
import { invalidate, useApi } from '@/lib/hooks';
import { cls } from '@/lib/format';
import { toast } from '@/lib/toast';
import { Badge, Button, ErrorBlock, Meter, PageHead, Panel, SkeletonRows } from '@/components/ui';
import { useServer } from '../context';

// ---------- the running install ----------
const jobs = signal<Record<string, Job | null>>({});
const dismissed = signal<string | null>(null);

export function trackJob(server: string, job: Job) {
  jobs.value = { ...jobs.peek(), [server]: job };
}

export function useJob(server: string): Job | null {
  return jobs.value[server] ?? null;
}

/** Progress of the current install, floating over every extension page so the page under it never moves. */
export function JobDock() {
  const { id, socket, can } = useServer();
  const job = useJob(id);
  const running = job?.status === 'running';
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try {
        const next = await ext.job(id);
        if (!alive) return;
        const before = jobs.peek()[id];
        if (next && next.status !== 'running' && (before?.id !== next.id || before.status === 'running')) {
          // An install that ended before this page was opened isn't news.
          if (before?.id === next.id) {
            invalidate(`ext:${id}`);
            invalidate(`server:${id}`);
          } else dismissed.value = next.id;
        }
        jobs.value = { ...jobs.peek(), [id]: next };
      } catch {
        /* the next round tries again */
      }
      if (alive && jobs.peek()[id]?.status === 'running') timer = setTimeout(poll, 900);
    };
    poll();
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [id, running]);

  // Good news leaves by itself; a restart offer, a note or an error waits for a click.
  const waits = running || job?.status !== 'done' || !!job?.notes.length || socket.state.value === 'running';
  useEffect(() => {
    if (waits || !job) return;
    const t = setTimeout(() => (dismissed.value = job.id), 8000);
    return () => clearTimeout(t);
  }, [job?.id, waits]);

  if (!job || (dismissed.value === job.id && !running)) return null;
  const online = socket.state.value === 'running';
  const failed = job.status === 'failed' || job.status === 'cancelled';
  return (
    <div class="ext-dock job" role="status">
      <div class="row">
        <span class={cls('ext-dock-icon', failed ? 'danger' : !running && 'ok')} aria-hidden="true">
          {running ? <span class="spin" /> : failed ? <CircleAlert /> : <Check />}
        </span>
        <div class="grow">
          <div class="truncate ext-dock-title">{job.title}</div>
          <div class="ext-dock-sub">
            {running ? (
              <>
                <span class="truncate">{job.step}</span>
                {job.total > 1 ? (
                  <span class="tabular nowrap">
                    {job.done} of {job.total}
                  </span>
                ) : null}
              </>
            ) : job.status === 'cancelled' ? (
              'Cancelled. Your files were not changed.'
            ) : failed ? (
              job.error
            ) : online ? (
              'Installed. Restart the server to use it.'
            ) : (
              'Installed. It is used the next time the server starts.'
            )}
          </div>
        </div>
        {running && job.cancellable && can('file.create') ? (
          <Button
            size="sm"
            loading={busy}
            onClick={async () => {
              setBusy(true);
              await ext.cancelJob(id).catch(toast.error);
              setBusy(false);
            }}
          >
            Cancel
          </Button>
        ) : null}
        {!running ? (
          <>
            {!failed && online && can('control.restart') ? (
              <Button
                size="sm"
                onClick={() => {
                  dismissed.value = job.id;
                  setPower(id, 'restart').then(() => toast('Restarting the server.'), toast.error);
                }}
              >
                <RotateCw /> Restart
              </Button>
            ) : null}
            <Button size="sm" variant="ghost" icon aria-label="Dismiss" onClick={() => (dismissed.value = job.id)}>
              <X />
            </Button>
          </>
        ) : null}
      </div>
      {running ? <div class={cls('ext-dock-bar', !job.total && 'busy')}>{job.total ? <Meter value={job.done + 0.15} max={job.total} /> : <Meter value={30} max={100} />}</div> : null}
      {!running && job.notes.length ? (
        <ul class="ext-dock-notes">
          {job.notes.map((n) => (
            <li key={n}>{n}</li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

export function useInfo(id: string) {
  return useApi(`ext:${id}:info`, () => ext.info(id));
}

// ---------- projects ----------
/** Fetch's icon, and a simple stand-in for Modrinth. */
export function SourceMark({ source }: { source: SourceId }) {
  if (source === 'fetch')
    return (
      <svg class="ext-mark" viewBox="0 0 14 14" shape-rendering="crispEdges" aria-hidden="true">
        <path fill="#0a1029" d="M4 0h6v1h-6zM2 1h2v1h-2zM10 1h2v1h-2zM1 2h1v1h-1zM12 2h1v1h-1zM1 3h1v1h-1zM12 3h1v1h-1zM0 4h1v1h-1zM13 4h1v1h-1zM0 5h1v1h-1zM13 5h1v1h-1zM0 6h1v1h-1zM13 6h1v1h-1zM0 7h1v1h-1zM13 7h1v1h-1zM0 8h1v1h-1zM13 8h1v1h-1zM0 9h1v1h-1zM13 9h1v1h-1zM1 10h1v1h-1zM12 10h1v1h-1zM1 11h1v1h-1zM12 11h1v1h-1zM2 12h2v1h-2zM10 12h2v1h-2zM4 13h6v1h-6z" />
        <path fill="#f7ce2e" d="M4 1h6v1h-6zM3 2h8v1h-8zM2 3h1v1h-1zM4 3h6v1h-6zM11 3h1v1h-1zM1 4h3v1h-3zM5 4h4v1h-4zM10 4h3v1h-3zM1 5h3v1h-3zM5 5h4v1h-4zM10 5h2v1h-2zM1 6h3v1h-3zM5 6h4v1h-4zM10 6h2v1h-2zM1 7h3v1h-3zM5 7h4v1h-4zM10 7h2v1h-2zM1 8h3v1h-3zM5 8h4v1h-4zM10 8h2v1h-2zM1 9h3v1h-3zM5 9h4v1h-4zM10 9h1v1h-1zM2 10h1v1h-1zM4 10h6v1h-6zM3 11h6v1h-6zM4 12h1v1h-1z" />
        <path fill="#fff8d6" d="M2 2h1v1h-1zM11 2h1v1h-1zM3 3h1v1h-1zM10 3h1v1h-1zM4 4h1v1h-1zM9 4h1v1h-1zM4 5h1v1h-1zM9 5h1v1h-1zM4 6h1v1h-1zM9 6h1v1h-1zM4 7h1v1h-1zM9 7h1v1h-1zM4 8h1v1h-1zM9 8h1v1h-1zM4 9h1v1h-1zM9 9h1v1h-1zM3 10h1v1h-1zM10 10h1v1h-1zM2 11h1v1h-1zM11 11h1v1h-1z" />
        <path fill="#d9a514" d="M12 5h1v1h-1zM12 6h1v1h-1zM12 7h1v1h-1zM12 8h1v1h-1zM11 9h2v1h-2zM11 10h1v1h-1zM9 11h2v1h-2zM5 12h5v1h-5z" />
      </svg>
    );
  return (
    <svg class="ext-mark" viewBox="0 0 14 14" fill="none" stroke="#1bb85c" stroke-width="1.7" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true">
      <circle cx="7" cy="7" r="5.9" />
      <path d="M4.6 9.2V5.2L7 7.6l2.4-2.4v4" />
    </svg>
  );
}

export function SourceTag({ source }: { source: SourceId }) {
  return (
    <span class="ext-source-tag">
      <SourceMark source={source} /> {SOURCE_NAMES[source]}
    </span>
  );
}

export function SourceSwitch({ sources, value, onValue }: { sources: SourceId[]; value: SourceId; onValue: (s: SourceId) => void }) {
  if (sources.length < 2) return null;
  return (
    <div class="ext-seg" role="radiogroup" aria-label="Source">
      {sources.map((s) => (
        <button key={s} type="button" role="radio" aria-checked={s === value} class={cls(s === value && 'active')} onClick={() => onValue(s)}>
          <SourceMark source={s} /> {SOURCE_NAMES[s]}
        </button>
      ))}
    </div>
  );
}

export function ProjectIcon({ source, project, size = 48 }: { source: SourceId; project: { id: string; has_icon: boolean; title: string }; size?: number }) {
  const [bad, setBad] = useState(false);
  return (
    <span class="ext-icon" style={{ width: size, height: size }}>
      {project.has_icon && !bad ? <img src={`/extensions/icon/${source}/${encodeURIComponent(project.id)}`} alt="" loading="lazy" width={size} height={size} onError={() => setBad(true)} /> : <Package aria-hidden="true" />}
    </span>
  );
}

export function ProjectBadges({ project }: { project: Project }) {
  return (
    <>
      {project.side === 'client' ? <Badge kind="warn">Players only</Badge> : null}
      {project.requires_external ? (
        <span title="It needs something that isn't on Fetch. You see what before you install.">
          <Badge kind="warn">Extra download needed</Badge>
        </span>
      ) : null}
      {project.ai === 'generated' ? <Badge>Made with AI</Badge> : project.ai === 'assisted' ? <Badge>AI-assisted</Badge> : null}
    </>
  );
}

/** Dependency names, each leading to where it can be found: its page here, or the author's link. */
export function DependencyLinks({ base, items }: { base: string; items: Dependency[] }) {
  return (
    <>
      {items.map((d, n) => {
        const name = d.name || 'Another project';
        return (
          <span key={`${d.project_id}:${d.name}`}>
            {n ? ', ' : null}
            {d.source && d.project_id ? (
              <Link href={`${base}/${d.source}/${encodeURIComponent(d.project_id)}`}>{name}</Link>
            ) : d.link ? (
              <a href={d.link} title={d.link} target="_blank" rel="noreferrer noopener">
                {name}
              </a>
            ) : (
              name
            )}
          </span>
        );
      })}
    </>
  );
}

/** Whether a jar looks like it holds the plugin with this name. The panel's `is_named` does the same. */
export function isNamed(file: string, name: string): boolean {
  if (!name) return false;
  const low = file.toLowerCase();
  const want = name.toLowerCase();
  for (let at = low.indexOf(want); at >= 0; at = low.indexOf(want, at + 1)) {
    if (!/[\p{L}\p{N}]/u.test(file[at - 1] || '') && !/\p{Ll}/u.test(file[at + want.length] || '')) return true;
  }
  return false;
}

export function ChannelBadge({ channel }: { channel: string }) {
  if (channel === 'release' || channel === 'stable' || channel === 'recommended') return null;
  return <Badge kind={channel === 'alpha' ? 'danger' : 'warn'}>{channel}</Badge>;
}

const LABELS: Record<string, string> = { neoforge: 'NeoForge', bungeecord: 'BungeeCord' };
export const loaderLabel = (l: string) => LABELS[l] || l.charAt(0).toUpperCase() + l.slice(1).replace(/-/g, ' ');

export function count(n: number): string {
  if (n < 1000) return String(n);
  const [v, u] = n < 1e6 ? [n / 1e3, 'k'] : [n / 1e6, 'M'];
  return `${v >= 100 ? Math.round(v) : Math.floor(v * 10) / 10}${u}`;
}

/** "1.21.8, 1.21.7, 1.21.6 ..." to "1.21.6 to 1.21.8", following the real release order. */
export function gameRange(versions: string[], order: string[]): string {
  if (!versions.length) return 'Any version';
  const known = versions.filter((v) => order.includes(v)).sort((a, b) => order.indexOf(b) - order.indexOf(a));
  if (!known.length) return versions.slice(0, 3).join(', ');
  if (known.length === 1) return known[0];
  const first = known[0];
  const last = known[known.length - 1];
  if (known.length === 2) return `${first}, ${last}`;
  const span = order.indexOf(first) - order.indexOf(last) + 1;
  return span === known.length ? `${first} to ${last}` : `${first} to ${last}, not all`;
}

/** Like useApi, but the old results stay on screen while new ones load. */
export function useSearch<T>(key: string, load: (signal: AbortSignal) => Promise<T>) {
  const [data, setData] = useState<T>();
  const [error, setError] = useState<unknown>(null);
  const [loading, setLoading] = useState(true);
  const [round, setRound] = useState(0);
  const ref = useRef(load);
  ref.current = load;
  useEffect(() => {
    const ctrl = new AbortController();
    setLoading(true);
    ref
      .current(ctrl.signal)
      .then((d) => {
        if (ctrl.signal.aborted) return;
        setData(d);
        setError(null);
        setLoading(false);
      })
      .catch((e) => {
        if (ctrl.signal.aborted) return;
        setError(e);
        setLoading(false);
      });
    return () => ctrl.abort();
  }, [key, round]);
  return { data, error, loading, retry: () => setRound((n) => n + 1) };
}

/** "Paper 1.21.8" */
export const runsOn = (i: { software_label: string; game_version: string | null }) => [i.software_label, i.game_version].filter(Boolean).join(' ');

/** A page's head and placeholder while the server is being looked at. */
export function Head({ title, error, reload }: { title: string; error: unknown; reload: () => void }) {
  return (
    <>
      <PageHead title={title} sub={error ? undefined : 'Looking at the server.'} />
      {error ? (
        <ErrorBlock error={error} retry={reload} />
      ) : (
        <Panel flush>
          <SkeletonRows rows={8} height={34} />
        </Panel>
      )}
    </>
  );
}
