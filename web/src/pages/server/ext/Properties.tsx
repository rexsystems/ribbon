import { ComponentChildren } from 'preact';
import { useMemo, useState } from 'preact/hooks';
import { FileText, Lock } from 'lucide-preact';
import { ext } from '@/api/extensions';
import { useApi, useTitle } from '@/lib/hooks';
import { plural } from '@/lib/format';
import { toast } from '@/lib/toast';
import { Button, Empty, ErrorBlock, FieldLabel, Input, LinkButton, PageHead, Panel, SearchInput, Select, Switch } from '@/components/ui';
import { useServer } from '../context';
import { Head } from './shared';
import { GROUPS, PROPS, Prop } from './properties-list';

const COLORS: Record<string, string> = {
  0: '#000000', 1: '#0000aa', 2: '#00aa00', 3: '#00aaaa', 4: '#aa0000', 5: '#aa00aa', 6: '#ffaa00', 7: '#aaaaaa',
  8: '#555555', 9: '#5555ff', a: '#55ff55', b: '#55ffff', c: '#ff5555', d: '#ff55ff', e: '#ffff55', f: '#ffffff',
};

/** The two lines as the multiplayer menu draws them, with § color codes. */
function Motd({ text }: { text: string }) {
  const lines = text.split('\n').slice(0, 2);
  return (
    <div class="ext-motd" aria-label="Preview">
      {lines.map((line, i) => {
        const out: ComponentChildren[] = [];
        let style: Record<string, string> = {};
        for (const [n, part] of line.split('§').entries()) {
          let body = part;
          if (n) {
            const code = (part[0] || '').toLowerCase();
            body = part.slice(1);
            if (COLORS[code]) style = { color: COLORS[code] };
            else if (code === 'l') style = { ...style, fontWeight: '700' };
            else if (code === 'o') style = { ...style, fontStyle: 'italic' };
            else if (code === 'n') style = { ...style, textDecoration: 'underline' };
            else if (code === 'm') style = { ...style, textDecoration: 'line-through' };
            else if (code === 'r') style = {};
          }
          if (body) out.push(<span style={style}>{body}</span>);
        }
        return <div key={i}>{out.length ? out : '\u00a0'}</div>;
      })}
    </div>
  );
}

export default function Properties() {
  const { id, data: server, can } = useServer();
  useTitle(`${server.server.name} · Properties`);
  const { data, error, reload } = useApi(`ext:${id}:properties`, () => ext.properties(id));
  const [edits, setEdits] = useState<Record<string, string>>({});
  const [q, setQ] = useState('');
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<unknown>(null);

  const saved = useMemo(() => new Map((data?.entries || []).map((e) => [e.key, e.value])), [data]);
  const managed = new Set(data?.managed || []);
  const mayEdit = can('file.create');
  if (!data) return <Head title="Properties" error={error} reload={reload} />;

  const changed = Object.entries(edits).filter(([k, v]) => saved.get(k) !== v);
  const set = (k: string, v: string) => setEdits((e) => ({ ...e, [k]: v }));
  const known = new Map(PROPS.map((p) => [p.key, p]));
  const t = q.trim().toLowerCase();
  const all: Prop[] = [...PROPS.filter((p) => saved.has(p.key)), ...[...saved.keys()].filter((k) => !known.has(k)).map((key) => ({ key, group: 'other' }) as Prop)];
  const match = all.filter((p) => !t || `${p.key} ${p.label || ''} ${p.help || ''}`.toLowerCase().includes(t));

  const save = async () => {
    setBusy(true);
    setProblem(null);
    try {
      await ext.saveProperties(id, Object.fromEntries(changed));
      await reload();
      setEdits({});
      toast('Properties saved. Restart the server to apply them.');
    } catch (e) {
      setProblem(e);
    }
    setBusy(false);
  };

  const field = (p: Prop) => {
    const value = edits[p.key] ?? saved.get(p.key) ?? '';
    const locked = managed.has(p.key);
    const off = locked || !mayEdit;
    const label = (
      <>
        {p.label || p.key}
        {locked ? <Lock class="ext-lock" aria-hidden="true" /> : null}
      </>
    );
    const help = locked ? 'Set by the panel.' : p.help;
    if (p.type === 'bool' || (!p.type && (value === 'true' || value === 'false')))
      return (
        <div class="ext-toggle" key={p.key}>
          <div class="grow">
            <div class="label">{label}</div>
            {help ? <div class="help">{help}</div> : null}
          </div>
          <Switch checked={value === 'true'} disabled={off} onChange={(v) => set(p.key, String(v))} label={<span class="sr-only">{p.label || p.key}</span>} />
        </div>
      );
    if (p.options) {
      const options = p.options.some(([v]) => v === value) ? p.options : [[value, value || 'Not set'] as [string, string], ...p.options];
      return <Select key={p.key} label={label} help={help} value={value} disabled={off} onValue={(v) => set(p.key, v)} options={options.map(([v, l]) => ({ value: v, label: l }))} />;
    }
    if (p.key === 'motd')
      return (
        <div class="full ext-motd-field" key={p.key}>
          <div class="field">
            <FieldLabel for="ext-motd">{label}</FieldLabel>
            <textarea id="ext-motd" class="textarea" rows={2} value={value} disabled={off} onInput={(e) => set(p.key, (e.target as HTMLTextAreaElement).value.split('\n').slice(0, 2).join('\n'))} />
            <div class="help">{help}</div>
          </div>
          <Motd text={value} />
        </div>
      );
    return <Input key={p.key} label={label} help={help} type={p.type === 'number' ? 'number' : p.secret ? 'password' : 'text'} min={p.min} max={p.max} value={value} disabled={off} autoComplete="off" spellcheck={false} onValue={(v) => set(p.key, v)} />;
  };

  return (
    <>
      <PageHead title="Properties" sub="The settings in server.properties. They apply after a restart." actions={saved.size > 2 ? <SearchInput value={q} onValue={setQ} placeholder="Search properties" /> : null} />
      {saved.size <= 2 ? (
        <Panel>
          <Empty title={data.exists ? 'Start the server once' : 'No server.properties yet'} icon={<FileText aria-hidden="true" />}>
            <div>Minecraft writes this file on its first start. Come back after that.</div>
            <div class="mt-sm">
              <LinkButton href={`/server/${id}`} size="sm">
                Go to the console
              </LinkButton>
            </div>
          </Empty>
        </Panel>
      ) : (
        <div class="stack">
          {GROUPS.map(([g, title]) => {
            const list = match.filter((p) => p.group === g);
            if (!list.length) return null;
            const isToggle = (p: Prop) => p.type === 'bool' || (!p.type && ['true', 'false'].includes(saved.get(p.key) || ''));
            const plain = list.filter((p) => !isToggle(p));
            const toggles = list.filter(isToggle);
            return (
              <Panel title={title} key={g}>
                {plain.length ? <div class="form-grid">{plain.map(field)}</div> : null}
                {toggles.length ? <div class={plain.length ? 'ext-toggles after' : 'ext-toggles'}>{toggles.map(field)}</div> : null}
              </Panel>
            );
          })}
          {!match.length ? (
            <Panel>
              <Empty title="No property matches" />
            </Panel>
          ) : null}
        </div>
      )}
      {changed.length ? (
        <div class="ext-dock save" role="region" aria-label="Unsaved changes">
          {problem ? <ErrorBlock error={problem} /> : null}
          <div class="row">
            <span class="grow ext-dock-title">{plural(changed.length, 'unsaved change')}</span>
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => (setEdits({}), setProblem(null))}>
              Discard
            </Button>
            <Button size="sm" variant="primary" loading={busy} onClick={save}>
              Save
            </Button>
          </div>
        </div>
      ) : null}
    </>
  );
}
