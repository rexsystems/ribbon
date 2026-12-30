import { useState } from 'preact/hooks';
import { ActivityLog, activity } from '@/api/client';
import { useApi } from '@/lib/hooks';
import { ago, dateTime } from '@/lib/format';
import { Avatar } from './Avatar';
import { Badge, Empty, ErrorBlock, Loading, Pager, Button } from './ui';
import { X } from 'lucide-preact';

function actorName(log: ActivityLog): string {
  const a: any = log.relationships?.actor;
  if (!a || a.object === 'null_resource') return 'System';
  return a.attributes?.username || 'Unknown';
}

// Turn "server:file.rename" + properties into a readable line without a translation table.
function describe(log: ActivityLog): string {
  const p = log.properties || {};
  const parts: string[] = [];
  if (p.directory) parts.push(`in ${p.directory}`);
  if (Array.isArray(p.files)) {
    const fs = p.files.map((f: any) => (typeof f === 'string' ? f : f?.from && f?.to ? `${f.from} → ${f.to}` : JSON.stringify(f)));
    parts.push(fs.slice(0, 4).join(', ') + (fs.length > 4 ? ` and ${fs.length - 4} more` : ''));
  }
  for (const key of ['file', 'name', 'command', 'action', 'email', 'identifier', 'fingerprint', 'url', 'old', 'new', 'variable', 'value', 'allocation']) {
    if (p[key] !== undefined && typeof p[key] !== 'object') parts.push(`${key}: ${p[key]}`);
  }
  return parts.join(' · ');
}

export function ActivityList({ server }: { server?: string }) {
  const [page, setPage] = useState(1);
  const [event, setEvent] = useState<string>('');
  const { data, error, loading, reload } = useApi(`activity:${server || 'account'}:${page}:${event}`, () => activity({ server }, { page, event: event || undefined }));

  return (
    <div class="panel">
      {event ? (
        <div class="panel-head">
          <span class="small muted">Filtered by event</span>
          <Badge kind="accent">{event}</Badge>
          <Button size="sm" variant="ghost" icon aria-label="Clear filter" onClick={() => (setEvent(''), setPage(1))}>
            <X />
          </Button>
        </div>
      ) : null}
      {error ? (
        <div class="panel-body">
          <ErrorBlock error={error} retry={reload} />
        </div>
      ) : loading && !data ? (
        <Loading />
      ) : !data?.items.length ? (
        <Empty title="No activity yet" />
      ) : (
        <ul class="activity">
          {data.items.map((log) => (
            <li key={log.id}>
              <Avatar name={actorName(log)} email={(log.relationships?.actor as any)?.attributes?.email} />
              <div class="activity-main">
                <div class="row-wrap">
                  <strong>{actorName(log)}</strong>
                  <button class="activity-event" title="Filter by this event" onClick={() => (setEvent(log.event), setPage(1))}>
                    {log.event}
                  </button>
                  {log.is_api ? <Badge>API</Badge> : null}
                </div>
                {describe(log) ? <div class="activity-desc mono">{describe(log)}</div> : null}
              </div>
              <div class="activity-meta">
                <span title={dateTime(log.timestamp)}>{ago(log.timestamp)}</span>
                {log.ip ? <span class="mono">{log.ip}</span> : null}
              </div>
            </li>
          ))}
        </ul>
      )}
      {data ? <Pager page={data.pagination.current_page} totalPages={data.pagination.total_pages} onPage={setPage} /> : null}
    </div>
  );
}
