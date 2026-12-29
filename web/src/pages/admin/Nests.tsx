import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { Link, Route, Switch, useLocation } from 'wouter-preact';
import { Plus, Upload, Download, Trash2, Pencil, Egg as EggIcon } from 'lucide-preact';
import { nests as api, Egg, EggVar } from '@/api/admin';
import { rel } from '@/api/fractal';
import { useApi, useTitle, invalidate } from '@/lib/hooks';
import { ApiError } from '@/lib/http';
import { toast } from '@/lib/toast';
import { Alert, Badge, Button, Checkbox, ConfirmModal, Empty, ErrorBlock, FormModal, Input, Loading, PageHead, Panel, Tabs, Textarea } from '@/components/ui';
import { LazyCodeEditor } from '@/components/LazyCodeEditor';
import { EggLibrary } from './EggLibrary';

// ---------- nests ----------
export function NestsList() {
  useTitle('Nests');
  const [, navigate] = useLocation();
  const { data, error, loading, reload } = useApi('admin:nests:list', () => api.all({ include: 'eggs,servers' }));
  const [open, setOpen] = useState(false);
  const [library, setLibrary] = useState(false);
  const [name, setName] = useState('');
  const [desc, setDesc] = useState('');
  return (
    <div>
      <PageHead
        title="Nests"
        sub="Nests group eggs, the templates that define how a game server is installed and started. Pterodactyl eggs (PTDL_v1 and PTDL_v2) import as is."
        actions={
          <>
            <Button onClick={() => setLibrary(true)}>
              <EggIcon /> Egg library
            </Button>
            <Button variant="primary" onClick={() => (setName(''), setDesc(''), setOpen(true))}>
              <Plus /> New nest
            </Button>
          </>
        }
      />
      <EggLibrary open={library} onClose={() => setLibrary(false)} />
      <ErrorBlock error={error} retry={reload} />
      <Panel flush>
        {loading && !data ? (
          <Loading />
        ) : !data?.length ? (
          <Empty title="No nests" icon={<EggIcon />} />
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th class="hide-sm">Description</th>
                  <th class="num">Eggs</th>
                  <th class="num">Servers</th>
                </tr>
              </thead>
              <tbody>
                {data.map((n) => (
                  <tr key={n.id}>
                    <td>
                      <Link href={`/admin/nests/${n.id}`} class="cell-link">
                        {n.name}
                      </Link>
                      <div class="faint xs">{n.author}</div>
                    </td>
                    <td class="hide-sm muted small">{n.description}</td>
                    <td class="num">{rel(n, 'eggs').length}</td>
                    <td class="num">{rel(n, 'servers').length}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Panel>
      <FormModal
        open={open}
        onClose={() => setOpen(false)}
        title="New nest"
        submitLabel="Create nest"
        onSubmit={async () => {
          const n = await api.create({ name: name.trim(), description: desc.trim() });
          invalidate('admin:nests');
          navigate(`/admin/nests/${n.id}`);
        }}
      >
        <Input label="Name" value={name} onValue={setName} required />
        <Textarea label="Description" value={desc} onValue={setDesc} rows={3} />
      </FormModal>
    </div>
  );
}

export function NestView({ id }: { id: number }) {
  const [, navigate] = useLocation();
  const { data: nest, error, loading, reload, mutate } = useApi(`admin:nest:${id}`, () => api.get(id, 'eggs,servers'));
  useTitle(nest ? `${nest.name} · Nests` : 'Nest');
  const [edit, setEdit] = useState(false);
  const [del, setDel] = useState(false);
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState('');
  const [desc, setDesc] = useState('');
  const [newEgg, setNewEgg] = useState({ name: '', description: '', docker_image: '', startup: '' });
  const fileRef = useRef<HTMLInputElement>(null);
  const [importing, setImporting] = useState(false);

  if (loading && !nest) return <Loading />;
  if (!nest) return <ErrorBlock error={error} retry={reload} />;
  const eggs = rel<Egg>(nest, 'eggs');

  const importFile = async (file: File) => {
    setImporting(true);
    try {
      const json = JSON.parse(await file.text());
      if (!json || typeof json !== 'object' || !String(json?.meta?.version || '').startsWith('PTDL_')) throw new Error('This file is not a Pterodactyl egg export (PTDL_v1 or PTDL_v2).');
      const egg = await api.importEgg(id, json);
      invalidate('admin:nests');
      toast(`Imported ${egg.name}.`);
      reload();
    } catch (e) {
      toast.error(e instanceof SyntaxError ? new Error('The file is not valid JSON.') : e);
    } finally {
      setImporting(false);
    }
  };

  return (
    <div>
      <PageHead
        back={{ href: '/admin/nests', label: 'Nests' }}
        title={nest.name}
        sub={nest.description || undefined}
        actions={
          <>
            <Button onClick={() => (setName(nest.name), setDesc(nest.description || ''), setEdit(true))}>
              <Pencil /> Edit
            </Button>
            <Button variant="danger" icon aria-label="Delete nest" onClick={() => setDel(true)}>
              <Trash2 />
            </Button>
          </>
        }
      />
      <Panel
        flush
        title="Eggs"
        actions={
          <div class="row">
            <Button size="sm" loading={importing} onClick={() => fileRef.current?.click()}>
              <Upload /> Import egg
            </Button>
            <input
              ref={fileRef}
              type="file"
              accept="application/json,.json"
              hidden
              onChange={(e) => {
                const t = e.target as HTMLInputElement;
                if (t.files?.[0]) importFile(t.files[0]);
                t.value = '';
              }}
            />
            <Button size="sm" variant="primary" onClick={() => (setNewEgg({ name: '', description: '', docker_image: '', startup: '' }), setCreating(true))}>
              <Plus /> New egg
            </Button>
          </div>
        }
      >
        {!eggs.length ? (
          <Empty title="No eggs in this nest">Import an egg JSON file (Pterodactyl and Pelican eggs work) or create one from scratch.</Empty>
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th class="hide-sm">Description</th>
                  <th class="hide-sm">Author</th>
                  <th class="shrink" />
                </tr>
              </thead>
              <tbody>
                {eggs.map((e) => (
                  <tr key={e.id}>
                    <td>
                      <Link href={`/admin/nests/${id}/eggs/${e.id}`} class="cell-link">
                        {e.name}
                      </Link>
                    </td>
                    <td class="hide-sm muted small" style={{ maxWidth: 420 }}>
                      <div class="truncate">{e.description}</div>
                    </td>
                    <td class="hide-sm faint small">{e.author}</td>
                    <td class="shrink">
                      <Button size="sm" variant="ghost" icon aria-label={`Export ${e.name}`} title="Export" onClick={() => exportEgg(id, e)}>
                        <Download />
                      </Button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Panel>
      <FormModal
        open={edit}
        onClose={() => setEdit(false)}
        title="Edit nest"
        onSubmit={async () => {
          const n = await api.update(id, { name: name.trim(), description: desc.trim() });
          mutate((p) => ({ ...p!, ...n }));
          invalidate('admin:nests');
        }}
      >
        <Input label="Name" value={name} onValue={setName} required />
        <Textarea label="Description" value={desc} onValue={setDesc} rows={3} />
      </FormModal>
      <FormModal
        open={creating}
        onClose={() => setCreating(false)}
        size="wide"
        title="New egg"
        submitLabel="Create egg"
        onSubmit={async () => {
          const e = await api.createEgg(id, {
            name: newEgg.name.trim(),
            description: newEgg.description.trim(),
            docker_images: { [newEgg.docker_image.trim()]: newEgg.docker_image.trim() },
            startup: newEgg.startup.trim(),
            config: { files: {}, startup: { done: '' }, logs: {}, stop: '^C', file_denylist: [], extends: null },
            script: { privileged: true, install: '#!/bin/bash\n', entry: 'bash', container: 'ghcr.io/pterodactyl/installers:debian', extends: null },
          });
          invalidate('admin:nests');
          navigate(`/admin/nests/${id}/eggs/${e.id}`);
        }}
      >
        <Input label="Name" value={newEgg.name} onValue={(v) => setNewEgg((p) => ({ ...p, name: v }))} required />
        <Textarea label="Description" value={newEgg.description} onValue={(v) => setNewEgg((p) => ({ ...p, description: v }))} rows={2} />
        <Input label="Docker image" value={newEgg.docker_image} onValue={(v) => setNewEgg((p) => ({ ...p, docker_image: v }))} mono required placeholder="ghcr.io/pterodactyl/yolks:java_21" />
        <Textarea label="Startup command" value={newEgg.startup} onValue={(v) => setNewEgg((p) => ({ ...p, startup: v }))} mono rows={2} />
      </FormModal>
      <ConfirmModal
        open={del}
        onClose={() => setDel(false)}
        title="Delete nest"
        confirmLabel="Delete nest"
        onConfirm={async () => {
          await api.remove(id);
          invalidate('admin:nests');
          navigate('/admin/nests');
        }}
      >
        A nest can only be deleted when no servers use its eggs. All eggs in it are deleted too.
      </ConfirmModal>
    </div>
  );
}

async function exportEgg(nest: number, egg: Pick<Egg, 'id' | 'name'>) {
  try {
    const json = await api.exportEgg(nest, egg.id);
    const blob = new Blob([JSON.stringify(json, null, 4)], { type: 'application/json' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = `egg-${egg.name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '')}.json`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  } catch (e) {
    toast.error(e);
  }
}

// ---------- eggs ----------
export function EggView({ nest, egg: eggId }: { nest: number; egg: number }) {
  const [, navigate] = useLocation();
  const { data: egg, error, loading, reload, mutate } = useApi(`admin:egg:${nest}:${eggId}`, () => api.egg(nest, eggId, 'variables'));
  useTitle(egg ? `${egg.name} · Eggs` : 'Egg');
  const [del, setDel] = useState(false);
  if (loading && !egg) return <Loading />;
  if (!egg) return <ErrorBlock error={error} retry={reload} />;
  const base = `/admin/nests/${nest}/eggs/${eggId}`;
  const save = async (body: Record<string, any>) => {
    const n = await api.updateEgg(nest, eggId, body);
    mutate((p) => ({ ...p!, ...n, relationships: p?.relationships }));
    invalidate('admin:nests');
    toast('Egg saved.');
  };
  return (
    <div>
      <PageHead
        back={{ href: `/admin/nests/${nest}`, label: 'Nest' }}
        title={egg.name}
        sub={<span class="mono">{egg.uuid}</span>}
        actions={
          <>
            <Button onClick={() => exportEgg(nest, egg)}>
              <Download /> Export
            </Button>
            <Button variant="danger" icon aria-label="Delete egg" onClick={() => setDel(true)}>
              <Trash2 />
            </Button>
          </>
        }
      />
      <Tabs
        items={[
          { href: base, label: 'Configuration', exact: true },
          { href: `${base}/variables`, label: `Variables (${rel(egg, 'variables').length})` },
          { href: `${base}/install`, label: 'Install script' },
        ]}
      />
      <Switch>
        <Route path={base}>
          <EggConfig egg={egg} onSave={save} />
        </Route>
        <Route path={`${base}/variables`}>
          <EggVariables nest={nest} egg={egg} reload={reload} />
        </Route>
        <Route path={`${base}/install`}>
          <EggInstall egg={egg} onSave={save} />
        </Route>
      </Switch>
      <ConfirmModal
        open={del}
        onClose={() => setDel(false)}
        title="Delete egg"
        confirmLabel="Delete egg"
        onConfirm={async () => {
          await api.deleteEgg(nest, eggId);
          invalidate('admin:nests');
          navigate(`/admin/nests/${nest}`);
        }}
      >
        Eggs used by servers cannot be deleted.
      </ConfirmModal>
    </div>
  );
}

const pretty = (v: unknown) => JSON.stringify(v ?? {}, null, 2);

function imagesToText(images: Record<string, string>): string {
  return Object.entries(images || {})
    .map(([k, v]) => (k === v ? v : `${k}|${v}`))
    .join('\n');
}
function textToImages(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of text.split('\n').map((l) => l.trim()).filter(Boolean)) {
    const [a, b] = line.includes('|') ? line.split('|', 2).map((s) => s.trim()) : [line, line];
    out[a] = b;
  }
  return out;
}

function JsonField({ label, value, onChange, help, error }: { label: string; value: string; onChange: (v: string) => void; help?: string; error?: string | null }) {
  return (
    <div class="field">
      <span class="label">{label}</span>
      <div class="code-box">
        <LazyCodeEditor value={value} language="json" onChange={onChange} />
      </div>
      {error ? <div class="err">{error}</div> : help ? <div class="help">{help}</div> : null}
    </div>
  );
}

function EggConfig({ egg, onSave }: { egg: Egg; onSave: (b: Record<string, any>) => Promise<void> }) {
  const init = () => ({
    name: egg.name,
    description: egg.description || '',
    images: imagesToText(egg.docker_images),
    startup: egg.startup,
    stop: egg.config.stop || '',
    files: pretty(egg.config.files),
    cstartup: pretty(egg.config.startup),
    logs: pretty(egg.config.logs),
    denylist: (egg.config.file_denylist || []).join('\n'),
  });
  const [v, setV] = useState(init);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [jsonErr, setJsonErr] = useState<Record<string, string>>({});
  useEffect(() => setV(init()), [egg.id, egg.updated_at]);
  const set = (k: keyof ReturnType<typeof init>) => (x: string) => setV((p) => ({ ...p, [k]: x }));
  const errors = error instanceof ApiError ? error.fields : {};

  const submit = async (e: Event) => {
    e.preventDefault();
    const parsed: Record<string, any> = {};
    const errs: Record<string, string> = {};
    for (const k of ['files', 'cstartup', 'logs'] as const) {
      try {
        parsed[k] = JSON.parse(v[k] || '{}');
      } catch (err: any) {
        errs[k] = `Invalid JSON: ${err.message}`;
      }
    }
    setJsonErr(errs);
    if (Object.keys(errs).length) return;
    setBusy(true);
    setError(null);
    try {
      await onSave({
        name: v.name.trim(),
        description: v.description,
        docker_images: textToImages(v.images),
        startup: v.startup,
        config: {
          files: parsed.files,
          startup: parsed.cstartup,
          logs: parsed.logs,
          stop: v.stop,
          file_denylist: v.denylist.split('\n').map((s) => s.trim()).filter(Boolean),
          extends: egg.config.extends,
        },
      });
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  };

  return (
    <form class="stack" onSubmit={submit}>
      {error && !Object.keys(errors).length ? <ErrorBlock error={error} /> : null}
      {egg.config.extends ? <Alert kind="info">Process configuration is inherited from egg #{egg.config.extends}. Values here override it.</Alert> : null}
      <div class="grid-2">
        <Panel title="Details">
          <div class="stack-sm">
            <Input label="Name" value={v.name} onValue={set('name')} error={errors.name} required />
            <Textarea label="Description" value={v.description} onValue={set('description')} error={errors.description} rows={3} />
            <div class="row-wrap small faint">
              <span>Author: {egg.author}</span>
              <Badge>#{egg.id}</Badge>
            </div>
          </div>
        </Panel>
        <Panel title="Runtime">
          <div class="stack-sm">
            <Textarea label="Docker images" value={v.images} onValue={set('images')} mono rows={4} error={errors.docker_images} help="One per line. Use Display name|image to give an image a friendly name." />
            <Input label="Stop command" value={v.stop} onValue={set('stop')} mono error={errors['config.stop']} help="Sent to the console to stop the server. ^C sends SIGINT." />
          </div>
        </Panel>
      </div>
      <Panel title="Startup command">
        <Textarea value={v.startup} onValue={set('startup')} mono rows={3} error={errors.startup} />
      </Panel>
      <Panel title="Process configuration" sub="How the daemon edits config files and detects that the server has started.">
        <div class="stack">
          <div class="grid-2">
            <JsonField label="Start configuration" value={v.cstartup} onChange={set('cstartup')} error={jsonErr.cstartup} help='For example {"done": ")! For help, type "}' />
            <JsonField label="Log configuration" value={v.logs} onChange={set('logs')} error={jsonErr.logs} />
          </div>
          <JsonField label="Configuration files" value={v.files} onChange={set('files')} error={jsonErr.files} help="Files the daemon rewrites before each start, with their parser and replacements." />
          <Textarea label="File denylist" value={v.denylist} onValue={set('denylist')} mono rows={3} help="Files users cannot edit, one per line." />
        </div>
      </Panel>
      <div class="row">
        <Button type="submit" variant="primary" class="right" loading={busy}>
          Save configuration
        </Button>
      </div>
    </form>
  );
}

function EggInstall({ egg, onSave }: { egg: Egg; onSave: (b: Record<string, any>) => Promise<void> }) {
  const [script, setScript] = useState(egg.script.install || '');
  const [container, setContainer] = useState(egg.script.container || '');
  const [entry, setEntry] = useState(egg.script.entry || 'bash');
  const [privileged, setPrivileged] = useState(!!egg.script.privileged);
  const [busy, setBusy] = useState(false);
  const saveRef = useRef<() => void>(() => {});
  const save = async () => {
    setBusy(true);
    try {
      await onSave({ script: { install: script, container: container.trim(), entry: entry.trim(), privileged, extends: egg.script.extends } });
    } catch (e) {
      toast.error(e);
    } finally {
      setBusy(false);
    }
  };
  saveRef.current = save;
  return (
    <div class="stack">
      {egg.script.extends ? <Alert kind="info">This egg uses the install script of egg #{egg.script.extends}.</Alert> : null}
      <Panel flush title="Install script" sub="Runs in a separate container when the server is installed or reinstalled. Files go in /mnt/server.">
        <div class="code-box tall" style={{ border: 0, borderRadius: 0 }}>
          <LazyCodeEditor value={script} language="shell" onChange={setScript} onSave={() => saveRef.current()} />
        </div>
      </Panel>
      <Panel>
        <div class="form-grid three">
          <Input label="Install container" value={container} onValue={setContainer} mono required />
          <Input label="Entrypoint" value={entry} onValue={setEntry} mono required />
          <div class="field" style={{ justifyContent: 'flex-end' }}>
            <Checkbox checked={privileged} onChange={setPrivileged} label="Run as a privileged container" />
          </div>
        </div>
      </Panel>
      <div class="row">
        <Button variant="primary" class="right" loading={busy} onClick={save}>
          Save install script
        </Button>
      </div>
    </div>
  );
}

function EggVariables({ nest, egg, reload }: { nest: number; egg: Egg; reload: () => void }) {
  const vars = useMemo(() => rel<EggVar>(egg, 'variables'), [egg]);
  const [edit, setEdit] = useState<EggVar | 'new' | null>(null);
  const [del, setDel] = useState<EggVar | null>(null);
  const blank = { name: '', description: '', env_variable: '', default_value: '', user_viewable: true, user_editable: true, rules: 'required|string|max:20' };
  const [v, setV] = useState(blank);
  useEffect(() => {
    if (!edit) return;
    setV(edit === 'new' ? blank : { name: edit.name, description: edit.description, env_variable: edit.env_variable, default_value: edit.default_value ?? '', user_viewable: !!edit.user_viewable, user_editable: !!edit.user_editable, rules: edit.rules });
  }, [edit]);
  const set = <K extends keyof typeof v>(k: K) => (x: (typeof v)[K]) => setV((p) => ({ ...p, [k]: x }));
  return (
    <div>
      <div class="row mb">
        <p class="small muted grow">Variables become environment variables in the container and can be used in the startup command as {'{{NAME}}'}.</p>
        <Button variant="primary" onClick={() => setEdit('new')}>
          <Plus /> New variable
        </Button>
      </div>
      {!vars.length ? (
        <Panel>
          <Empty title="No variables" />
        </Panel>
      ) : (
        <div class="grid-2">
          {vars.map((x) => (
            <Panel
              key={x.id}
              title={x.name}
              sub={<span class="mono">{x.env_variable}</span>}
              actions={
                <div class="actions">
                  <Button size="sm" variant="ghost" icon aria-label="Edit variable" onClick={() => setEdit(x)}>
                    <Pencil />
                  </Button>
                  <Button size="sm" variant="ghost" icon aria-label="Delete variable" onClick={() => setDel(x)}>
                    <Trash2 />
                  </Button>
                </div>
              }
            >
              <p class="small muted">{x.description}</p>
              <dl class="kv mt-sm">
                <dt>Default</dt>
                <dd class="mono">{x.default_value || <span class="faint">empty</span>}</dd>
                <dt>Rules</dt>
                <dd class="mono">{x.rules}</dd>
                <dt>Users</dt>
                <dd>{x.user_viewable ? (x.user_editable ? 'Can view and edit' : 'Can view') : 'Hidden'}</dd>
              </dl>
            </Panel>
          ))}
        </div>
      )}
      <FormModal
        open={!!edit}
        onClose={() => setEdit(null)}
        size="wide"
        title={edit === 'new' ? 'New variable' : 'Edit variable'}
        onSubmit={async () => {
          const body = { ...v, env_variable: v.env_variable.trim().toUpperCase() };
          if (edit === 'new') await api.createVariable(nest, egg.id, body);
          else await api.updateVariable(nest, egg.id, (edit as EggVar).id, body);
          reload();
        }}
      >
        <div class="form-grid">
          <Input label="Name" value={v.name} onValue={set('name')} required />
          <Input label="Environment variable" value={v.env_variable} onValue={set('env_variable')} mono required placeholder="SERVER_JARFILE" />
          <Textarea label="Description" value={v.description} onValue={set('description')} rows={2} fieldClass="full" />
          <Input label="Default value" value={v.default_value} onValue={set('default_value')} mono />
          <Input label="Validation rules" value={v.rules} onValue={set('rules')} mono required help="Laravel-style rules, for example required|string|max:20 or in:true,false." />
        </div>
        <div class="row-wrap">
          <Checkbox checked={v.user_viewable} onChange={set('user_viewable')} label="Users can see it" />
          <Checkbox checked={v.user_editable} onChange={set('user_editable')} label="Users can edit it" />
        </div>
      </FormModal>
      <ConfirmModal
        open={!!del}
        onClose={() => setDel(null)}
        title="Delete variable"
        confirmLabel="Delete"
        onConfirm={async () => {
          await api.deleteVariable(nest, egg.id, del!.id);
          reload();
        }}
      >
        <span class="mono">{del?.env_variable}</span> will be removed from every server using this egg.
      </ConfirmModal>
    </div>
  );
}

