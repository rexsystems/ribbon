import { useEffect, useState } from 'preact/hooks';
import { ext, SourceId, Version } from '@/api/extensions';
import { useApi, useTitle } from '@/lib/hooks';
import { bytes, plural } from '@/lib/format';
import { Alert, Checkbox, Empty, ErrorBlock, FormModal, PageHead, Panel, Select } from '@/components/ui';
import { useServer } from '../context';
import { Browse } from './Browse';
import { ProjectPage, useVersions } from './ProjectPage';
import { Head, runsOn, trackJob, useInfo } from './shared';

type Target = { source: SourceId; project: { id: string; title: string }; version?: Version };

export default function Modpacks({ base, rest }: { base: string; rest: string[] }) {
  const { id, data, can } = useServer();
  useTitle(`${data.server.name} · Modpacks`);
  const info = useInfo(id);
  const [target, setTarget] = useState<Target | null>(null);
  const i = info.data;
  if (!i) return <Head title="Modpacks" error={info.error} reload={info.reload} />;
  // Installing replaces files, so it needs both permissions.
  const mayInstall = can('file.create') && can('file.delete');
  const modal = target ? <PackModal target={target} onClose={() => setTarget(null)} /> : null;
  const [first, second] = rest;
  if (second && (first === 'fetch' || first === 'modrinth'))
    return (
      <>
        <ProjectPage
          server={id}
          kind="modpacks"
          source={first}
          id={decodeURIComponent(second)}
          info={i}
          back={{ href: base, label: 'Back to modpacks' }}
          canInstall={mayInstall}
          onInstall={(project, version) => setTarget({ source: first, project, version })}
        />
        {modal}
      </>
    );
  return (
    <>
      <PageHead title="Modpacks" sub={`This server runs ${runsOn(i)}. You see what changes before anything is installed.`} />
      {i.sources.modpacks.length ? (
        <Browse server={id} info={i} kind="modpacks" base={base} onInstall={mayInstall ? (source, project) => setTarget({ source, project }) : undefined} />
      ) : (
        <Panel>
          <Empty title="No source is turned on">An admin can turn on Fetch or Modrinth for this extension.</Empty>
        </Panel>
      )}
      {modal}
    </>
  );
}

function PackModal({ target, onClose }: { target: Target; onClose: () => void }) {
  const { id, socket } = useServer();
  const { source, project } = target;
  const versions = useVersions(id, 'modpacks', source, project.id);
  const [picked, setPicked] = useState(target.version?.id || '');
  const [clean, setClean] = useState(true);
  const [optional, setOptional] = useState(true);
  const [loader, setLoader] = useState(true);
  const [java, setJava] = useState(true);
  const list = versions.data?.data || [];
  const version = picked || versions.data?.meta.recommended || '';
  const preview = useApi(version ? `ext:${id}:pack:${source}:${version}` : null, () => ext.packPreview(id, source, project.id, version));
  const p = preview.data;
  useEffect(() => {
    if (p) setClean(p.existing_mods > 0);
  }, [p?.existing_mods, version]);
  const online = socket.state.value === 'running';
  const files = p ? p.files + (optional ? p.optional_files.length : 0) : 0;

  return (
    <FormModal
      open
      onClose={onClose}
      size="wide"
      title={`Install ${project.title}`}
      submitLabel="Install modpack"
      disabled={!p}
      onSubmit={async () =>
        trackJob(id, await ext.packInstall(id, { source, version, clean_mods: clean && !!p?.existing_mods, optional, loader: loader && p?.loader_plan === 'install', switch_java: java && loader && p?.loader_plan === 'install' && !!p?.java?.switch_to && p.java.can_switch }))
      }
    >
      <Select
        label="Version"
        value={version}
        onValue={setPicked}
        disabled={!versions.data}
        placeholder={versions.data ? (version ? undefined : 'Choose a version') : 'Loading versions'}
        options={list.map((v) => ({ value: v.id, label: `${v.number}${v.channel === 'release' ? '' : ` (${v.channel})`}` }))}
      />
      {versions.error || preview.error ? <ErrorBlock error={versions.error || preview.error} retry={versions.error ? versions.reload : preview.reload} /> : null}
      <dl class="ext-tiles">
        {[
          ['Minecraft', p?.game_version || 'Not given'],
          ['Loader', p?.loader ? `${p.loader.label} ${p.loader.version}` : 'None'],
          ['Download', p ? `${plural(files, 'file')}, ${bytes(p.size)}` : ''],
          ['Configs', p ? plural(p.overrides, 'file') : ''],
        ].map(([label, value]) => (
          <div key={label}>
            <dt>{label}</dt>
            <dd>{p ? value : preview.error ? 'Unknown' : <span class="skeleton" />}</dd>
          </div>
        ))}
      </dl>
      {p ? (
        <>
          {p.loader_plan === 'manual' ? (
            <Alert kind="warn" title={`This server needs ${p.loader!.label} ${p.loader!.version} for Minecraft ${p.game_version}`}>
              It runs {[p.server.label, p.server.game_version].filter(Boolean).join(' ')} now, so the mods won't load yet. {p.loader_hint}
            </Alert>
          ) : null}
          {p.replaced_total || (clean && p.existing_mods) ? (
            <Alert kind="warn" title="Files on this server are replaced">
              {p.replaced_total ? `${plural(p.replaced_total, 'file')} with the same name ${p.replaced_total === 1 ? 'is' : 'are'} overwritten. ` : ''}
              Make a backup first if you want to go back.
              {p.replaced_total ? (
                <details class="ext-files">
                  <summary>Show files</summary>
                  <ul class="mono">
                    {p.replaced.map((f) => (
                      <li key={f}>{f}</li>
                    ))}
                    {p.replaced_total > p.replaced.length ? <li>and {p.replaced_total - p.replaced.length} more</li> : null}
                  </ul>
                </details>
              ) : null}
            </Alert>
          ) : null}
          <div class="ext-options">
            {p.loader_plan === 'install' ? (
              <Checkbox checked={loader} onChange={setLoader} label={`Switch the server to ${p.loader!.label} ${p.loader!.version} for Minecraft ${p.game_version}`} desc={`It runs ${[p.server.label, p.server.game_version].filter(Boolean).join(' ')} now. The mods need this to load.`} />
            ) : null}
            {p.loader_plan === 'install' && loader && p.java?.switch_to && p.java.can_switch ? <Checkbox checked={java} onChange={setJava} label={`Switch to Java ${p.java.switch_to}`} desc={`The server uses Java ${p.java.current}, this Minecraft version needs another one.`} /> : null}
            {p.existing_mods ? <Checkbox checked={clean} onChange={setClean} label={`Remove the ${plural(p.existing_mods, 'mod')} installed now`} desc="Mods from another pack often crash the server together with these." /> : null}
            {p.optional_files.length ? <Checkbox checked={optional} onChange={setOptional} label={`Include ${plural(p.optional_files.length, 'optional file')}`} desc={p.optional_files.map((f) => f.split('/').pop()).slice(0, 4).join(', ')} /> : null}
          </div>
          {p.java && !p.java.fits && !(p.java.switch_to && p.java.can_switch) ? <Alert kind="warn">This Minecraft version needs Java {p.java.minimum}, the server uses Java {p.java.current}. Change the Docker image on the Startup page.</Alert> : null}
          {p.client_only ? <p class="faint xs">{plural(p.client_only, 'file')} only for players {p.client_only === 1 ? 'is' : 'are'} left out.</p> : null}
          {online ? <Alert>The server is running. Stop it first, so it doesn't save over the new configs.</Alert> : null}
        </>
      ) : null}
    </FormModal>
  );
}
