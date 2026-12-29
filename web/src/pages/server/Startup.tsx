import { useEffect, useState } from 'preact/hooks';
import { startup as api, EggVariable, StartupInfo } from '@/api/client';
import { useServer } from './context';
import { useApi, useTitle } from '@/lib/hooks';
import { toast } from '@/lib/toast';
import { Alert, Badge, Button, ErrorBlock, Loading, PageHead, Panel, Select, Switch, Textarea, CopyButton } from '@/components/ui';

function ruleOptions(rules: string): string[] | null {
  const r = rules.split('|').find((x) => x.startsWith('in:'));
  return r ? r.slice(3).split(',') : null;
}

export default function Startup() {
  const { id, data, can, mutate: mutateServer } = useServer();
  useTitle(`${data.server.name} · Startup`);
  const { data: info, error, loading, reload, mutate } = useApi(`startup:${id}`, () => api.get(id));
  const [image, setImage] = useState(data.server.docker_image);
  const [savingImage, setSavingImage] = useState(false);
  useEffect(() => setImage(data.server.docker_image), [data.server.docker_image]);
  const editable = can('startup.update');

  if (loading && !info) return <Loading />;
  const images = Object.entries(info?.docker_images || {});
  const customImage = !images.some(([, v]) => v === data.server.docker_image);

  return (
    <div class="stack">
      <PageHead title="Startup" sub="How the server process is launched." />
      <ErrorBlock error={error} retry={reload} />
      {info ? (
        <>
          <div class="grid-2" style={{ gridTemplateColumns: 'minmax(0, 2fr) minmax(0, 1fr)' }}>
            <Panel title="Startup command">
              {info.startup_editable && editable ? (
                <CommandEditor id={id} info={info} onSaved={(r) => mutate((p) => ({ ...p!, ...r }))} />
              ) : (
                <>
                  <pre class="code startup-cmd">{info.startup_command}</pre>
                  <div class="row mt-sm">
                    <span class="faint xs grow">Variables are filled in when the server starts.</span>
                    <CopyButton text={info.startup_command} label="Copy command" />
                  </div>
                </>
              )}
            </Panel>
            <Panel title="Docker image">
              {images.length && !customImage && can('startup.docker-image') ? (
                <div class="stack-sm">
                  <Select value={image} onValue={setImage} options={images.map(([label, value]) => ({ value, label }))} aria-label="Docker image" />
                  <div class="row">
                    <Button
                      size="sm"
                      variant="primary"
                      class="right"
                      disabled={image === data.server.docker_image}
                      loading={savingImage}
                      onClick={async () => {
                        setSavingImage(true);
                        try {
                          await api.setImage(id, image);
                          mutateServer((p) => ({ ...p, server: { ...p.server, docker_image: image } }));
                          toast('Docker image updated. Restart the server to use it.');
                        } catch (e) {
                          toast.error(e);
                        } finally {
                          setSavingImage(false);
                        }
                      }}
                    >
                      Apply
                    </Button>
                  </div>
                </div>
              ) : (
                <div class="stack-sm">
                  <div class="codebox">
                    <span>{data.server.docker_image}</span>
                  </div>
                  {customImage ? <p class="faint xs">This server uses a custom image set by an administrator.</p> : null}
                </div>
              )}
            </Panel>
          </div>
          <div class="grid-2">
            {info.variables.map((v) => (
              <VariableCard
                key={v.env_variable}
                v={v}
                editable={editable && v.is_editable}
                onSaved={(nv, cmd) => mutate((p) => ({ ...p!, startup_command: cmd ?? p!.startup_command, variables: p!.variables.map((x) => (x.env_variable === nv.env_variable ? nv : x)) }))}
              />
            ))}
          </div>
          {!info.variables.length ? <Alert kind="info">This egg has no configurable variables.</Alert> : null}
        </>
      ) : null}
    </div>
  );
}

function CommandEditor({ id, info, onSaved }: { id: string; info: StartupInfo; onSaved: (r: Pick<StartupInfo, 'startup_command' | 'raw_startup_command'>) => void }) {
  const raw = info.raw_startup_command || '';
  const [text, setText] = useState(raw);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  useEffect(() => setText(raw), [raw]);
  const save = async (next: string | null) => {
    setBusy(true);
    setError('');
    try {
      onSaved(await api.setCommand(id, next));
      toast('Startup command saved. Restart the server to use it.');
    } catch (e: any) {
      setError(e?.message || 'Could not save.');
    } finally {
      setBusy(false);
    }
  };
  return (
    <div class="stack-sm">
      <Textarea aria-label="Startup command" mono rows={4} value={text} onValue={setText} error={error} help="Words in {{ }} are filled in from the variables below." />
      <div class="row">
        <CopyButton text={info.startup_command} label="Copy the filled in command" />
        <span class="grow" />
        {info.default_startup_command && raw !== info.default_startup_command ? (
          <Button size="sm" disabled={busy} onClick={() => save(null)}>
            Back to the default
          </Button>
        ) : null}
        <Button size="sm" variant="primary" loading={busy} disabled={text === raw || !text.trim()} onClick={() => save(text)}>
          Save
        </Button>
      </div>
    </div>
  );
}

function VariableCard({ v, editable, onSaved }: { v: EggVariable; editable: boolean; onSaved: (v: EggVariable, cmd?: string) => void }) {
  const { id } = useServer();
  const current = v.server_value ?? v.default_value ?? '';
  const [value, setValue] = useState(current);
  const [state, setState] = useState<'idle' | 'saving' | 'saved' | 'error'>('idle');
  const [err, setErr] = useState('');
  useEffect(() => setValue(v.server_value ?? v.default_value ?? ''), [v.server_value]);
  const opts = ruleOptions(v.rules);
  const isBool = opts && opts.length === 2 && opts.every((o) => ['0', '1', 'true', 'false'].includes(o));

  const save = async (next: string) => {
    if (next === current) return;
    setState('saving');
    setErr('');
    try {
      const r = await api.setVariable(id, v.env_variable, next);
      onSaved(r.variable, r.startup);
      setState('saved');
      setTimeout(() => setState('idle'), 1500);
    } catch (e: any) {
      setState('error');
      setErr(e?.message || 'Could not save.');
    }
  };

  return (
    <div class="panel var-card">
      <div class="panel-body stack-sm">
        <div class="spread">
          <div class="row" style={{ minWidth: 0 }}>
            <strong class="truncate">{v.name}</strong>
            {!v.is_editable ? <Badge>Read only</Badge> : null}
          </div>
          <span class="xs faint">{state === 'saving' ? 'Saving' : state === 'saved' ? 'Saved' : ''}</span>
        </div>
        {isBool ? (
          <Switch
            checked={value === opts![1] || value === 'true' || value === '1'}
            disabled={!editable}
            onChange={(on) => {
              const nv = on ? (opts!.includes('true') ? 'true' : '1') : opts!.includes('false') ? 'false' : '0';
              setValue(nv);
              save(nv);
            }}
            label={value}
          />
        ) : opts ? (
          <Select
            value={value}
            disabled={!editable}
            onValue={(nv) => {
              setValue(nv);
              save(nv);
            }}
            options={opts.map((o) => ({ value: o, label: o }))}
            aria-label={v.name}
          />
        ) : (
          <input
            class={`input mono ${state === 'error' ? 'invalid' : ''}`}
            value={value}
            disabled={!editable}
            aria-label={v.name}
            placeholder={v.default_value}
            onInput={(e) => setValue((e.target as HTMLInputElement).value)}
            onBlur={() => save(value)}
            onKeyDown={(e) => e.key === 'Enter' && (e.target as HTMLInputElement).blur()}
          />
        )}
        {err ? <div class="danger xs">{err}</div> : null}
        <p class="faint xs">{v.description}</p>
        <div class="xs faint mono">
          {v.env_variable}
          {v.rules ? <span> · {v.rules}</span> : null}
        </div>
      </div>
    </div>
  );
}
