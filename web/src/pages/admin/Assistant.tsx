import { useEffect, useState } from 'preact/hooks';
import { adminAssistant as api, Level, Settings } from '@/api/assistant';
import { useApi, useTitle } from '@/lib/hooks';
import { loadConfig } from '@/lib/store';
import { loadInfo, toggleDrawer } from '@/lib/assistant';
import { toast } from '@/lib/toast';
import { Alert, Button, Checkbox, ErrorBlock, Input, Loading, PageHead, Panel, Select, Switch } from '@/components/ui';

const LEVELS: { value: Level; label: string }[] = [
  { value: 'look', label: 'Look only' },
  { value: 'ask', label: 'Changes, asking before each one' },
  { value: 'edit', label: 'Changes, asking before risky ones' },
  { value: 'full', label: 'Everything, without asking' },
];

export default function Assistant() {
  useTitle('Assistant');
  const { data, error, reload, mutate } = useApi('admin:assistant', api.get);
  const [v, setV] = useState<Settings | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (data) setV(data);
  }, [data]);
  if (error && !data) return <ErrorBlock error={error} retry={reload} />;
  if (!v) return <Loading />;
  const set = <K extends keyof Settings>(k: K, x: Settings[K]) => setV({ ...v, [k]: x });
  const save = async (body: Partial<Settings>) => {
    setBusy(true);
    try {
      mutate(await api.update(body));
      await loadConfig();
      loadInfo();
      toast('Assistant settings saved.');
    } catch (e) {
      toast.error(e);
    }
    setBusy(false);
  };
  const { choices, enabled: _, ...rest } = v;
  const max = <T extends 'level_users' | 'level_admins'>(k: T, label: string) => <Select label={label} value={v[k]} onValue={(x) => set(k, x as Level)} options={LEVELS} />;
  return (
    <>
      <PageHead
        title="Assistant"
        sub="An AI that looks after servers. It acts as the person asking, so it can never do more than they can."
        back={{ href: '/admin/extensions', label: 'Extensions' }}
        actions={<Switch checked={v.enabled} disabled={busy} onChange={(enabled) => save({ enabled })} label={v.enabled ? 'On' : 'Off'} />}
      />
      <form
        class="stack"
        onSubmit={(e) => {
          e.preventDefault();
          save({ ...rest, daily: Math.max(0, Math.round(Number(v.daily)) || 0) });
        }}
      >
        {v.enabled ? (
          <Alert
            action={
              <Button size="sm" onClick={() => toggleDrawer(true)}>
                AI accounts
              </Button>
            }
          >
            Connect an AI account and share it to pay for everyone, or let people connect their own.
          </Alert>
        ) : null}
        <Panel title="Who can use it">
          <div class="ai-checks">
            <Checkbox checked={v.everyone} onChange={(x) => set('everyone', x)} label="All users" desc="Otherwise only admins see it." />
            <Checkbox checked={v.own} onChange={(x) => set('own', x)} label="People can connect their own AI account" desc="With an API key only they use. Admins always can." />
            <Checkbox
              checked={v.chatgpt_everyone}
              disabled={!v.own}
              onChange={(x) => set('chatgpt_everyone', x)}
              label="People can use their ChatGPT plan"
              desc="Admins always can. OpenAI wants apps that are sold or hosted for others to ask for approval first, so get that before you turn this on for customers."
            />
            <Checkbox checked={v.mcp} onChange={(x) => set('mcp', x)} label="Other AI apps can connect" desc="Claude Code, Codex, Cursor and others get the same tools over MCP, with an API key from the person's account. This is how someone uses their Claude plan." />
            <Checkbox checked={v.notify} onChange={(x) => set('notify', x)} label="Say when a server has a problem" desc="When a server crashes or prints an error, its owner sees it on every page of the panel, with a button that has the assistant find out why." />
            <Input label="Messages a day on a shared account" type="number" min={0} value={v.daily} onValue={(x) => set('daily', x as any)} help="Per person, admins not counted. 0 for no limit." fieldClass="ai-daily" />
          </div>
        </Panel>
        <Panel title="How far it may go" sub="People pick a level for each chat, up to this one.">
          <div class="form-grid">
            {max('level_users', 'Users')}
            {max('level_admins', 'Admins')}
          </div>
        </Panel>
        <Panel title="What it may touch" sub="Anything turned off here is out of its reach, at every level.">
          <div class="ai-groups">
            {choices.map((g) => (
              <Checkbox key={g.id} checked={v.groups.includes(g.id)} onChange={(on) => set('groups', on ? [...v.groups, g.id] : v.groups.filter((x) => x !== g.id))} label={g.name} desc={g.description} />
            ))}
          </div>
        </Panel>
        <div>
          <Button type="submit" variant="primary" loading={busy}>
            Save
          </Button>
        </div>
      </form>
    </>
  );
}
