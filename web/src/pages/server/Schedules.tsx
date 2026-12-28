import { useEffect, useState } from 'preact/hooks';
import { Link, useLocation } from 'wouter-preact';
import { CalendarClock, Plus, Play, Pencil, Trash2, Terminal, Power, Archive } from 'lucide-preact';
import { schedules, Schedule, Task, ScheduleInput } from '@/api/client';
import { useServer } from './context';
import { useApi, useTitle, invalidate } from '@/lib/hooks';
import { toast } from '@/lib/toast';
import { ago, dateTime } from '@/lib/format';
import { Badge, Button, Checkbox, ConfirmModal, Empty, ErrorBlock, FormModal, Input, Loading, PageHead, Panel, Select, Switch, Textarea, Alert } from '@/components/ui';

export function cronText(c: Schedule['cron']): string {
  return `${c.minute} ${c.hour} ${c.day_of_month} ${c.month} ${c.day_of_week}`;
}

const DAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
export function describeCron(c: Schedule['cron']): string {
  const { minute: m, hour: h, day_of_month: dom, month: mon, day_of_week: dow } = c;
  const num = (x: string) => /^\d+$/.test(x);
  const time = num(m) && num(h) ? `at ${h.padStart(2, '0')}:${m.padStart(2, '0')}` : null;
  if (m === '*' && h === '*' && dom === '*' && mon === '*' && dow === '*') return 'Every minute';
  if (/^\*\/\d+$/.test(m) && h === '*' && dom === '*' && mon === '*' && dow === '*') return `Every ${m.slice(2)} minutes`;
  if (num(m) && h === '*' && dom === '*' && mon === '*' && dow === '*') return `Every hour at minute ${m}`;
  if (num(m) && /^\*\/\d+$/.test(h) && dom === '*' && mon === '*' && dow === '*') return `Every ${h.slice(2)} hours at minute ${m}`;
  if (time && dom === '*' && mon === '*' && dow === '*') return `Every day ${time}`;
  if (time && dom === '*' && mon === '*' && num(dow)) return `Every ${DAYS[Number(dow) % 7]} ${time}`;
  if (time && num(dom) && mon === '*' && dow === '*') return `Day ${dom} of every month ${time}`;
  return 'Custom schedule';
}

const PRESETS: { label: string; cron: [string, string, string, string, string] }[] = [
  { label: 'Every 15 minutes', cron: ['*/15', '*', '*', '*', '*'] },
  { label: 'Every hour', cron: ['0', '*', '*', '*', '*'] },
  { label: 'Every 6 hours', cron: ['0', '*/6', '*', '*', '*'] },
  { label: 'Daily at 04:00', cron: ['0', '4', '*', '*', '*'] },
  { label: 'Weekly, Sunday 04:00', cron: ['0', '4', '*', '*', '0'] },
];

export default function Schedules() {
  const { id, data, can } = useServer();
  useTitle(`${data.server.name} · Schedules`);
  const [, navigate] = useLocation();
  const { data: list, error, loading, reload } = useApi(`schedules:${id}`, () => schedules.list(id));
  const [editing, setEditing] = useState(false);
  return (
    <div>
      <PageHead
        title="Schedules"
        sub="Run commands, power actions and backups on a timer."
        actions={
          can('schedule.create') ? (
            <Button variant="primary" onClick={() => setEditing(true)}>
              <Plus /> New schedule
            </Button>
          ) : null
        }
      />
      <ErrorBlock error={error} retry={reload} />
      <Panel flush>
        {loading && !list ? (
          <Loading />
        ) : !list?.length ? (
          <Empty title="No schedules" icon={<CalendarClock />}>
            Automate restarts, announcements and backups.
          </Empty>
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Runs</th>
                  <th class="hide-sm">Last run</th>
                  <th class="hide-sm">Next run</th>
                  <th class="shrink">Status</th>
                </tr>
              </thead>
              <tbody>
                {list.map((s) => (
                  <tr key={s.id} class="clickable" onClick={() => navigate(`/server/${id}/schedules/${s.id}`)} style={{ cursor: 'pointer' }}>
                    <td>
                      <Link href={`/server/${id}/schedules/${s.id}`} class="cell-link" onClick={(e) => e.stopPropagation()}>
                        {s.name}
                      </Link>
                      <div class="faint xs">{s.tasks.length} task{s.tasks.length === 1 ? '' : 's'}</div>
                    </td>
                    <td>
                      <div>{describeCron(s.cron)}</div>
                      <div class="faint xs mono">{cronText(s.cron)}</div>
                    </td>
                    <td class="hide-sm" title={dateTime(s.last_run_at)}>
                      {ago(s.last_run_at)}
                    </td>
                    <td class="hide-sm" title={dateTime(s.next_run_at)}>
                      {s.is_active ? ago(s.next_run_at) : '—'}
                    </td>
                    <td class="shrink">
                      {s.is_processing ? <Badge kind="warn" dot>Running</Badge> : s.is_active ? <Badge kind="ok">Active</Badge> : <Badge>Paused</Badge>}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Panel>
      <ScheduleForm open={editing} onClose={() => setEditing(false)} onSaved={(s) => navigate(`/server/${id}/schedules/${s.id}`)} />
    </div>
  );
}

function ScheduleForm({ open, onClose, schedule, onSaved }: { open: boolean; onClose: () => void; schedule?: Schedule; onSaved: (s: Schedule) => void }) {
  const { id } = useServer();
  const init = (): ScheduleInput => ({
    name: schedule?.name ?? '',
    minute: schedule?.cron.minute ?? '0',
    hour: schedule?.cron.hour ?? '*',
    day_of_month: schedule?.cron.day_of_month ?? '*',
    month: schedule?.cron.month ?? '*',
    day_of_week: schedule?.cron.day_of_week ?? '*',
    is_active: schedule?.is_active ?? true,
    only_when_online: schedule?.only_when_online ?? false,
  });
  const [v, setV] = useState<ScheduleInput>(init);
  useEffect(() => {
    if (open) setV(init());
  }, [open]);
  const set = <K extends keyof ScheduleInput>(k: K) => (x: ScheduleInput[K]) => setV((p) => ({ ...p, [k]: x }));
  const preview = describeCron({ minute: v.minute, hour: v.hour, day_of_month: v.day_of_month, month: v.month, day_of_week: v.day_of_week });
  return (
    <FormModal
      open={open}
      onClose={onClose}
      size="wide"
      title={schedule ? 'Edit schedule' : 'New schedule'}
      submitLabel={schedule ? 'Save' : 'Create schedule'}
      onSubmit={async () => {
        const s = await schedules.save(id, v, schedule?.id);
        invalidate(`schedules:${id}`);
        onSaved(s);
      }}
    >
      <Input label="Name" value={v.name} onValue={set('name')} required placeholder="Nightly restart" />
      <div>
        <div class="label mb" style={{ marginBottom: 6 }}>
          Presets
        </div>
        <div class="row-wrap">
          {PRESETS.map((p) => (
            <Button
              size="sm"
              key={p.label}
              onClick={() => setV((x) => ({ ...x, minute: p.cron[0], hour: p.cron[1], day_of_month: p.cron[2], month: p.cron[3], day_of_week: p.cron[4] }))}
            >
              {p.label}
            </Button>
          ))}
        </div>
      </div>
      <div class="form-grid" style={{ gridTemplateColumns: 'repeat(5, minmax(0, 1fr))' }}>
        <Input label="Minute" value={v.minute} onValue={set('minute')} mono required />
        <Input label="Hour" value={v.hour} onValue={set('hour')} mono required />
        <Input label="Day of month" value={v.day_of_month} onValue={set('day_of_month')} mono required />
        <Input label="Month" value={v.month} onValue={set('month')} mono required />
        <Input label="Day of week" value={v.day_of_week} onValue={set('day_of_week')} mono required />
      </div>
      <p class="small muted">
        {preview} · uses the node's timezone. Standard cron syntax: <span class="mono">*</span>, <span class="mono">*/5</span>, <span class="mono">1-5</span>, <span class="mono">1,15</span>.
      </p>
      <div class="col">
        <Switch checked={v.is_active} onChange={set('is_active')} label="Enabled" />
        <Switch checked={v.only_when_online} onChange={set('only_when_online')} label="Only run when the server is online" />
      </div>
    </FormModal>
  );
}

const ACTIONS = [
  { value: 'command', label: 'Send command' },
  { value: 'power', label: 'Power action' },
  { value: 'backup', label: 'Create backup' },
];

export function ScheduleView({ sid }: { sid: string }) {
  const { id, data, can } = useServer();
  const [, navigate] = useLocation();
  const { data: s, error, loading, reload, mutate } = useApi(`schedule:${id}:${sid}`, () => schedules.get(id, sid));
  useTitle(s ? `${s.name} · Schedules` : 'Schedule');
  const [edit, setEdit] = useState(false);
  const [del, setDel] = useState(false);
  const [task, setTask] = useState<Task | 'new' | null>(null);
  const [delTask, setDelTask] = useState<Task | null>(null);
  const [running, setRunning] = useState(false);

  if (loading && !s) return <Loading />;
  if (error && !s) return <ErrorBlock error={error} retry={reload} />;
  if (!s) return null;
  const tasks = [...s.tasks].sort((a, b) => a.sequence_id - b.sequence_id);

  return (
    <div>
      <PageHead
        back={{ href: `/server/${id}/schedules`, label: 'Schedules' }}
        title={s.name}
        sub={`${describeCron(s.cron)} · ${cronText(s.cron)}`}
        actions={
          <>
            {s.is_processing ? <Badge kind="warn" dot>Running</Badge> : s.is_active ? <Badge kind="ok">Active</Badge> : <Badge>Paused</Badge>}
            {can('schedule.update') ? (
              <Button
                loading={running}
                disabled={!tasks.length || s.is_processing}
                onClick={async () => {
                  setRunning(true);
                  try {
                    await schedules.execute(id, s.id);
                    toast('Schedule triggered.');
                    mutate((p) => ({ ...p!, is_processing: true }));
                    setTimeout(reload, 3000);
                  } catch (e) {
                    toast.error(e);
                  } finally {
                    setRunning(false);
                  }
                }}
              >
                <Play /> Run now
              </Button>
            ) : null}
            {can('schedule.update') ? (
              <Button onClick={() => setEdit(true)}>
                <Pencil /> Edit
              </Button>
            ) : null}
            {can('schedule.delete') ? (
              <Button variant="danger" icon aria-label="Delete schedule" onClick={() => setDel(true)}>
                <Trash2 />
              </Button>
            ) : null}
          </>
        }
      />
      <div class="grid-3 mb">
        <Panel>
          <div class="stat-label">Last run</div>
          <div title={dateTime(s.last_run_at)}>{ago(s.last_run_at)}</div>
        </Panel>
        <Panel>
          <div class="stat-label">Next run</div>
          <div title={dateTime(s.next_run_at)}>{s.is_active ? ago(s.next_run_at) : 'Paused'}</div>
        </Panel>
        <Panel>
          <div class="stat-label">Only when online</div>
          <div>{s.only_when_online ? 'Yes' : 'No'}</div>
        </Panel>
      </div>
      <Panel
        flush
        title="Tasks"
        sub="Run in order. Each delay is counted from the previous task."
        actions={
          can('schedule.update') ? (
            <Button size="sm" variant="primary" onClick={() => setTask('new')} disabled={tasks.length >= 10}>
              <Plus /> Add task
            </Button>
          ) : null
        }
      >
        {!tasks.length ? (
          <Empty title="No tasks yet">Add a task to make this schedule do something.</Empty>
        ) : (
          <ol class="tasks">
            {tasks.map((t, i) => {
              const Icon = t.action === 'power' ? Power : t.action === 'backup' ? Archive : Terminal;
              return (
                <li key={t.id}>
                  <span class="task-num">{i + 1}</span>
                  <Icon aria-hidden="true" class="task-icon" />
                  <div class="grow">
                    <div class="small">
                      {t.action === 'command' ? 'Send command' : t.action === 'power' ? 'Power action' : t.action === 'backup' ? 'Create backup' : t.action}
                      {t.time_offset ? <span class="faint"> · after {t.time_offset}s</span> : null}
                      {t.continue_on_failure ? <span class="faint"> · continues on failure</span> : null}
                      {t.is_queued ? <Badge kind="warn">Queued</Badge> : null}
                    </div>
                    {t.payload ? <div class="mono xs muted break">{t.payload}</div> : null}
                  </div>
                  {can('schedule.update') ? (
                    <div class="actions">
                      <Button size="sm" variant="ghost" icon aria-label="Edit task" onClick={() => setTask(t)}>
                        <Pencil />
                      </Button>
                      <Button size="sm" variant="ghost" icon aria-label="Delete task" onClick={() => setDelTask(t)}>
                        <Trash2 />
                      </Button>
                    </div>
                  ) : null}
                </li>
              );
            })}
          </ol>
        )}
      </Panel>
      <ScheduleForm open={edit} onClose={() => setEdit(false)} schedule={s} onSaved={(n) => mutate(() => n)} />
      <TaskForm
        open={task !== null}
        onClose={() => setTask(null)}
        task={task === 'new' ? undefined : task || undefined}
        schedule={s}
        backupsAllowed={data.server.feature_limits.backups > 0}
        onSaved={() => reload()}
      />
      <ConfirmModal
        open={del}
        onClose={() => setDel(false)}
        title="Delete schedule"
        confirmLabel="Delete schedule"
        onConfirm={async () => {
          await schedules.remove(id, s.id);
          invalidate(`schedules:${id}`);
          navigate(`/server/${id}/schedules`);
        }}
      >
        <strong>{s.name}</strong> and all of its tasks will be deleted.
      </ConfirmModal>
      <ConfirmModal
        open={!!delTask}
        onClose={() => setDelTask(null)}
        title="Delete task"
        confirmLabel="Delete task"
        onConfirm={async () => {
          await schedules.removeTask(id, s.id, delTask!.id);
          reload();
        }}
      >
        This task will be removed from the schedule.
      </ConfirmModal>
    </div>
  );
}

function TaskForm({ open, onClose, task, schedule, onSaved, backupsAllowed }: { open: boolean; onClose: () => void; task?: Task; schedule: Schedule; onSaved: () => void; backupsAllowed: boolean }) {
  const { id } = useServer();
  const [action, setAction] = useState('command');
  const [payload, setPayload] = useState('');
  const [offset, setOffset] = useState('0');
  const [cont, setCont] = useState(false);
  useEffect(() => {
    if (!open) return;
    setAction(task?.action ?? 'command');
    setPayload(task?.payload ?? '');
    setOffset(String(task?.time_offset ?? 0));
    setCont(task?.continue_on_failure ?? false);
  }, [open]);
  return (
    <FormModal
      open={open}
      onClose={onClose}
      title={task ? 'Edit task' : 'New task'}
      submitLabel={task ? 'Save task' : 'Add task'}
      onSubmit={async () => {
        await schedules.saveTask(id, schedule.id, { action, payload: action === 'power' ? payload || 'start' : payload, time_offset: Number(offset) || 0, continue_on_failure: cont }, task?.id);
        onSaved();
      }}
    >
      <Select
        label="Action"
        value={action}
        onValue={(v) => {
          setAction(v);
          setPayload(v === 'power' ? 'start' : '');
        }}
        options={ACTIONS.map((a) => ({ ...a, disabled: a.value === 'backup' && !backupsAllowed }))}
      />
      {action === 'command' ? (
        <Input label="Command" value={payload} onValue={setPayload} mono required placeholder="say Restarting in 5 minutes" />
      ) : action === 'power' ? (
        <Select
          label="Signal"
          value={payload || 'start'}
          onValue={setPayload}
          options={[
            { value: 'start', label: 'Start' },
            { value: 'restart', label: 'Restart' },
            { value: 'stop', label: 'Stop' },
            { value: 'kill', label: 'Terminate (kill)' },
          ]}
        />
      ) : (
        <>
          <Textarea label="Ignored files" value={payload} onValue={setPayload} mono rows={4} help="Optional. One pattern per line, like .gitignore. Locked backups are kept when the limit is reached." />
          <Alert kind="info">If the backup limit is reached, the oldest unlocked backup is deleted first.</Alert>
        </>
      )}
      <Input label="Delay (seconds)" type="number" min={0} max={900} value={offset} onValue={setOffset} help="Wait this long after the previous task before running. Maximum 900." />
      <Checkbox checked={cont} onChange={setCont} label="Continue on failure" desc="Run the following tasks even if this one fails." />
    </FormModal>
  );
}
