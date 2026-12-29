import { useEffect, useMemo, useState } from 'preact/hooks';
import { Link } from 'wouter-preact';
import { FilePlus2, FolderOpen, Pencil, RotateCw, Save } from 'lucide-preact';
import { EggVariable, files, startup as api, StartupInfo } from '@/api/client';
import { useApi } from '@/lib/hooks';
import { cls } from '@/lib/format';
import { toast } from '@/lib/toast';
import { Button, Field, Input, Panel, Switch } from '@/components/ui';
import { useServer } from './context';

// What a language egg calls the same thing.
const MAIN = ['MAIN_FILE', 'BOT_JS_FILE', 'PY_FILE', 'JS_FILE', 'LUA_FILE', 'JARFILE', 'PROJECT_FILE', 'EXECUTABLE'];
const PACKAGES = ['NODE_PACKAGES', 'PY_PACKAGES', 'BUN_PACKAGES', 'LIT_PACKAGES'];
const REPO = ['GIT_ADDRESS'];
const BRANCH = ['BRANCH', 'GIT_BRANCH'];
const AUTO_UPDATE = ['AUTO_UPDATE'];

interface Lang {
  match: RegExp;
  ext: RegExp;
  packages?: string;
  /** Ready-made start commands; {file} is the main file. */
  commands: string[];
  /** More of them, for servers that have this file. */
  project?: [file: string, commands: string[]];
  /** A first program to run in an empty server. */
  hello?: string;
}
const LANGS: Lang[] = [
  { match: /bun/i, ext: /\.(js|ts|mjs|tsx)$/, packages: 'discord.js hono', commands: ['bun run {file}', 'bun --watch {file}'], project: ['package.json', ['bun install && bun run {file}', 'bun install && bun start']], hello: "console.log('Hello from Bun');\nsetInterval(() => {}, 1000); // keeps the server running\n" },
  { match: /deno/i, ext: /\.(js|ts|mjs)$/, commands: ['./deno run -A {file}'], project: ['deno.json', ['./deno task start']], hello: "console.log('Hello from Deno');\nsetInterval(() => {}, 1000); // keeps the server running\n" },
  { match: /node/i, ext: /\.(js|mjs|cjs|ts)$/, packages: 'discord.js express', commands: ['node {file}', 'npx -y tsx {file}'], project: ['package.json', ['npm install && node {file}', 'npm install && npm start', 'npm install && npm run build && npm start']], hello: "console.log('Hello from Node.js');\nsetInterval(() => {}, 1000); // keeps the server running\n" },
  { match: /python/i, ext: /\.py$/, packages: 'discord.py flask', commands: ['python -u {file}'], project: ['requirements.txt', ['pip install --prefix .local -r requirements.txt && python -u {file}']], hello: "import time\n\nprint('Hello from Python', flush=True)\nwhile True:  # keeps the server running\n    time.sleep(1)\n" },
  { match: /java/i, ext: /\.jar$/, commands: ['java -Xms128M -XX:MaxRAMPercentage=90.0 -jar {file}'] },
  { match: /dotnet/i, ext: /\.(csproj|dll|sln)$/, commands: ['dotnet run --project {file}', 'dotnet {file}'] },
  { match: /go(lang)?[:_]/i, ext: /^[^.]+$/, commands: ['./{file}', 'go run .'] },
  { match: /rust/i, ext: /\.toml$/, commands: ['cargo run --release'] },
  { match: /dart/i, ext: /\.dart$/, commands: ['dart pub get && dart run'] },
  { match: /elixir/i, ext: /\.exs?$/, commands: ['mix deps.get && mix run --no-halt'] },
  { match: /luvit|lua|debian/i, ext: /\.lua$/, commands: ['./luvit {file}'], hello: "print('Hello from Lua')\nrequire('timer').setInterval(1000, function() end) -- keeps the server running\n" },
];

const valueOf = (v?: EggVariable) => (v ? v.server_value ?? v.default_value ?? '' : '');

/** Console page of a server that runs the user's own code: what runs, with which packages, from which repository. */
export function AppPanel() {
  const { id, can } = useServer();
  const { data: info, mutate } = useApi(can('startup.read') ? `startup:${id}` : null, () => api.get(id));
  if (!info?.runs_code) return null;
  return <AppForm key={id} info={info} onSaved={mutate} />;
}

function AppForm({ info, onSaved }: { info: StartupInfo; onSaved: (fn: (p: StartupInfo | undefined) => StartupInfo) => void }) {
  const { id, data, socket, can } = useServer();
  const find = (names: string[]) => info.variables.find((v) => names.includes(v.env_variable));
  const vars = { main: find(MAIN), packages: find(PACKAGES), repo: find(REPO), branch: find(BRANCH), update: find(AUTO_UPDATE) };
  type Key = keyof typeof vars;
  const lang = LANGS.find((l) => l.match.test(data.server.docker_image));
  const stored = useMemo(() => ({ main: valueOf(vars.main), packages: valueOf(vars.packages), repo: valueOf(vars.repo), branch: valueOf(vars.branch), update: valueOf(vars.update), command: info.raw_startup_command || '' }), [info]);
  const [v, setV] = useState(stored);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState<'' | 'save' | 'restart'>('');
  useEffect(() => setV(stored), [stored]);
  const root = useApi(can('file.read') ? `files:${id}:/` : null, () => files.list(id, '/'));

  const writable = can('startup.update');
  const set = (k: keyof typeof v) => (x: string) => {
    setV((p) => ({ ...p, [k]: x }));
    if (errors[k]) setErrors((e) => ({ ...e, [k]: '' }));
  };
  const changed = (Object.keys(v) as (keyof typeof v)[]).filter((k) => v[k] !== stored[k]);
  const running = socket.state.value !== null && socket.state.value !== 'offline';

  const save = async (then: 'save' | 'restart') => {
    setBusy(then);
    const errs: Record<string, string> = {};
    let next = info;
    for (const k of changed) {
      try {
        if (k === 'command') next = { ...next, ...(await api.setCommand(id, v.command.trim() || null)) };
        else {
          const r = await api.setVariable(id, vars[k as Key]!.env_variable, v[k]);
          next = { ...next, startup_command: r.startup ?? next.startup_command, variables: next.variables.map((x) => (x.env_variable === r.variable.env_variable ? r.variable : x)) };
        }
      } catch (e: any) {
        errs[k] = e?.message || 'Could not save.';
      }
    }
    onSaved(() => next);
    setErrors(errs);
    setBusy('');
    if (Object.keys(errs).length) return;
    if (then === 'restart') {
      socket.power(running ? 'restart' : 'start');
      toast(running ? 'Saved. Restarting.' : 'Saved. Starting.');
    } else if (changed.length) toast(running ? 'Saved. It is used after the next restart.' : 'Saved.');
  };

  const names = (root.data || []).filter((f) => f.is_file).map((f) => f.name);
  const main = v.main.replace(/^\/?(home\/container\/)?/, '');
  const inRoot = main && !main.includes('/');
  const missing = !!root.data && inRoot && !names.includes(main);
  const suggestions = lang ? names.filter((n) => lang.ext.test(n) && n !== main && !/^(package|tsconfig)/.test(n)).slice(0, 4) : [];
  // Saved with the variable, so the field above keeps working; shown with the file's name.
  const command = (c: string) => c.replace('{file}', vars.main ? `{{${vars.main.env_variable}}}` : main);
  const shown = (c: string) => c.replace('{file}', main || 'your file');
  const commands = lang ? [...(lang.project && names.includes(lang.project[0]) ? lang.project[1] : []), ...lang.commands] : [];
  /** A start command of your own may not look at a setting at all. */
  const unused = (k: Key) => !!info.startup_editable && !!vars[k] && !v.command.includes(vars[k]!.env_variable);
  const UNUSED = "The start command below doesn't use this.";
  const text = (f: string) => /\.(jar|dll)$/.test(f) || vars.main?.env_variable === 'EXECUTABLE';

  const createMain = async () => {
    try {
      await files.write(id, `/${main}`, lang?.hello || '');
      toast(`Created ${main}.`);
      root.reload();
    } catch (e) {
      toast.error(e);
    }
  };

  return (
    <Panel
      class="app-panel"
      title="Your app"
      sub="What this server runs."
      actions={
        writable ? (
          <div class="row">
            <Button size="sm" disabled={!changed.length || !!busy} loading={busy === 'save'} onClick={() => save('save')}>
              <Save /> Save
            </Button>
            {can(running ? 'control.restart' : 'control.start') ? (
              <Button size="sm" variant="primary" disabled={!!busy || !socket.connected.value} loading={busy === 'restart'} onClick={() => save('restart')}>
                <RotateCw /> {changed.length ? 'Save and ' : ''}
                {running ? (changed.length ? 'restart' : 'Restart') : changed.length ? 'start' : 'Start'}
              </Button>
            ) : null}
          </div>
        ) : null
      }
    >
      <div class="stack">
        <div class="form-grid">
          {vars.main ? (
            <div class="stack-sm">
              <Input label="Main file" mono value={v.main} onValue={set('main')} error={errors.main} disabled={!writable || !vars.main.is_editable} help={missing ? undefined : unused('main') ? UNUSED : 'The file that starts your app.'} />
              {missing ? (
                <div class="app-hint">
                  <span class="warn small">{main} doesn't exist yet.</span>
                  {can('file.create') && !text(main) ? (
                    <Button size="sm" onClick={createMain}>
                      <FilePlus2 /> Create it
                    </Button>
                  ) : null}
                </div>
              ) : null}
              <div class="chips">
                {!missing && main && !text(main) && can('file.read-content') ? (
                  <Link href={`/server/${id}/files/edit?file=${encodeURIComponent(`/${main}`)}`} class="chip">
                    <Pencil /> Edit
                  </Link>
                ) : null}
                <Link href={`/server/${id}/files`} class="chip">
                  <FolderOpen /> All files
                </Link>
                {writable && vars.main.is_editable
                  ? suggestions.map((n) => (
                      <button type="button" class="chip mono" key={n} onClick={() => set('main')(n)}>
                        {n}
                      </button>
                    ))
                  : null}
              </div>
            </div>
          ) : null}
          {vars.packages ? <Input label="Extra packages" mono value={v.packages} onValue={set('packages')} error={errors.packages} disabled={!writable || !vars.packages.is_editable} placeholder={lang?.packages} help={unused('packages') ? UNUSED : 'Installed on every start, separated by spaces.'} /> : null}
          {vars.repo ? <Input label="Git repository" mono value={v.repo} onValue={set('repo')} error={errors.repo} disabled={!writable || !vars.repo.is_editable} placeholder="https://github.com/you/your-app" help="Cloned when the server is (re)installed." /> : null}
          {vars.branch || vars.update ? (
            <div class="stack-sm">
              {vars.branch ? <Input label="Branch" mono value={v.branch} onValue={set('branch')} error={errors.branch} disabled={!writable || !vars.branch.is_editable} placeholder="main" /> : null}
              {vars.update ? <Switch checked={v.update === '1'} onChange={(on) => set('update')(on ? '1' : '0')} disabled={!writable || !vars.update.is_editable} label="Pull the newest code on every start" /> : null}
              {vars.update && unused('update') ? <p class="faint xs">{UNUSED}</p> : null}
            </div>
          ) : null}
        </div>
        {info.startup_editable ? (
          <Field label="Start command" error={errors.command} help={v.command.includes('{{') ? 'Words in {{ }} are filled in from the settings above and the Startup page.' : undefined}>
            {(fid) => (
              <>
                <textarea id={fid} class={cls('textarea mono app-command', errors.command && 'invalid')} rows={3} value={v.command} disabled={!writable} spellcheck={false} onInput={(e) => set('command')((e.target as HTMLTextAreaElement).value)} />
                {writable ? (
                  <div class="chips">
                    {commands.map((c) => (
                      <button type="button" class={cls('chip mono', command(c) === v.command && 'on')} key={c} onClick={() => set('command')(command(c))}>
                        {shown(c)}
                      </button>
                    ))}
                    {info.default_startup_command && info.default_startup_command !== v.command ? (
                      <button type="button" class="chip" onClick={() => set('command')(info.default_startup_command!)}>
                        Back to the default
                      </button>
                    ) : null}
                  </div>
                ) : null}
              </>
            )}
          </Field>
        ) : null}
      </div>
    </Panel>
  );
}
