import { useMemo, useState } from 'preact/hooks';
import { Link } from 'wouter-preact';
import { ArrowUp, Package, RefreshCw, Trash2 } from 'lucide-preact';
import { Dependency, ext, InstalledFile, KnownFile, ServerInfo, SourceId, SOURCE_NAMES, Version } from '@/api/extensions';
import { ApiState, useApi, useTitle } from '@/lib/hooks';
import { bytes, plural } from '@/lib/format';
import { toast } from '@/lib/toast';
import { Alert, Badge, Button, Checkbox, ConfirmModal, Empty, ErrorBlock, FormModal, LinkButton, PageHead, Panel, SearchInput, Select, SkeletonRows, Tabs } from '@/components/ui';
import { useServer } from '../context';
import { Browse } from './Browse';
import { ProjectPage, useVersions } from './ProjectPage';
import { DependencyLinks, gameRange, Head, isNamed, loaderLabel, ProjectIcon, runsOn, SourceTag, trackJob, useInfo } from './shared';

type Target = { source: SourceId; project: { id: string; title: string }; version?: Version };
type Known = { data: KnownFile[]; meta: { unavailable: string[] } };

export default function Content({ base, rest }: { base: string; rest: string[] }) {
  const { id, data, can } = useServer();
  const info = useInfo(id);
  const noun = info.data?.content === 'mod' ? 'Mods' : info.data?.content === 'plugin' ? 'Plugins' : 'Plugins and mods';
  useTitle(`${data.server.name} · ${noun}`);
  const files = useApi(`ext:${id}:installed`, () => ext.installed(id));
  // Reads new jars once to recognise them, so it takes longer than the list itself.
  const known = useApi<Known>(can('file.read-content') && files.data?.length ? `ext:${id}:updates` : null, () => ext.updates(id));
  const [target, setTarget] = useState<Target | null>(null);
  const installed = useMemo(() => new Set((known.data?.data || []).map((k) => `${k.source}:${k.project}`)), [known.data]);

  const i = info.data;
  if (!i) return <Head title={noun} error={info.error} reload={info.reload} />;
  const modal = target ? <InstallModal base={base} target={target} info={i} files={files.data || []} known={known.data?.data || []} onClose={() => setTarget(null)} /> : null;

  const [first, second] = rest;
  if (second && (first === 'fetch' || first === 'modrinth'))
    return (
      <>
        <ProjectPage
          server={id}
          kind="content"
          source={first}
          id={decodeURIComponent(second)}
          info={i}
          back={{ href: base, label: `Back to ${noun.toLowerCase()}` }}
          canInstall={can('file.create')}
          onInstall={(project, version) => setTarget({ source: first, project, version })}
        />
        {modal}
      </>
    );

  const updates = (known.data?.data || []).filter((k) => k.update);
  return (
    <>
      <PageHead title={noun} sub={`This server runs ${runsOn(i)}. Changes apply after a restart.`} />
      {i.software === 'vanilla' ? (
        <Alert kind="warn" title="Vanilla loads no plugins or mods">
          Switch to Paper for plugins or Fabric for mods first.
        </Alert>
      ) : null}
      <Tabs
        base={base}
        items={[
          { href: '', label: 'Browse', exact: true },
          {
            href: '/installed',
            label: (
              <>
                Installed
                {files.data?.length ? <span class="ext-count">{files.data.length}</span> : null}
                {updates.length ? <Badge kind="accent">{plural(updates.length, 'update')}</Badge> : null}
              </>
            ),
          },
        ]}
      />
      {first === 'installed' ? (
        <Installed base={base} info={i} files={files} known={known} onUpdate={setTarget} />
      ) : i.sources.content.length ? (
        <Browse key={i.software} server={id} info={i} kind="content" base={base} installed={installed} onInstall={can('file.create') ? (source, project) => setTarget({ source, project }) : undefined} />
      ) : (
        <Panel>
          <Empty title="No source is turned on">An admin can turn on Fetch or Modrinth for this extension.</Empty>
        </Panel>
      )}
      {modal}
    </>
  );
}

function Installed({ base, info, files, known, onUpdate }: { base: string; info: ServerInfo; files: ApiState<InstalledFile[]>; known: ApiState<Known>; onUpdate: (t: Target) => void }) {
  const { id, can } = useServer();
  const [q, setQ] = useState('');
  const [remove, setRemove] = useState<InstalledFile | null>(null);
  const [busy, setBusy] = useState(false);
  const facts = new Map((known.data?.data || []).map((k) => [`${k.folder}/${k.file}`, k]));
  const updates = (known.data?.data || []).filter((k) => k.update);
  const t = q.trim().toLowerCase();
  const rows = (files.data || [])
    .filter((f) => !t || f.file.toLowerCase().includes(t) || facts.get(`${f.folder}/${f.file}`)?.title.toLowerCase().includes(t))
    .sort((a, b) => Number(b.loaded) - Number(a.loaded));
  const mayUpdate = can('file.create') && can('file.delete');
  const checking = known.loading && !known.data;

  const update = async (list: KnownFile[]) => {
    setBusy(true);
    try {
      const items = list.map((k) => ({ source: k.source, version: k.update!.id, replaces: k.file }));
      trackJob(id, await ext.install(id, items, true));
    } catch (e) {
      toast.error(e);
    }
    setBusy(false);
  };
  const [refreshing, setRefreshing] = useState(false);
  const refresh = async () => {
    setRefreshing(true);
    await Promise.all([files.reload(), known.reload()]);
    setRefreshing(false);
  };

  if (files.error && !files.data) return <ErrorBlock error={files.error} retry={files.reload} />;
  return (
    <>
      <div class="ext-toolbar">
        <SearchInput class="grow" value={q} onValue={setQ} placeholder="Search installed files" />
        <Button loading={refreshing} onClick={refresh}>
          {refreshing ? null : <RefreshCw />} Check for updates
        </Button>
        {mayUpdate && updates.length ? (
          <Button variant="primary" loading={busy} onClick={() => update(updates)}>
            {busy ? null : <ArrowUp />} Update {updates.length > 1 ? `all ${updates.length}` : '1 file'}
          </Button>
        ) : null}
      </div>
      {known.error && !known.data ? <ErrorBlock error={known.error} retry={known.reload} /> : null}
      {known.data?.meta.unavailable.length ? <Alert kind="warn">{known.data.meta.unavailable.join(' and ')} didn't answer, so some names and updates may be missing.</Alert> : null}
      <section class="panel">
        {!files.data ? (
          <SkeletonRows rows={6} height={30} />
        ) : !files.data.length ? (
          <Empty title="Nothing installed yet" icon={<Package aria-hidden="true" />}>
            <div>What you install or upload shows up here.</div>
            <div class="mt-sm">
              <LinkButton href={base} size="sm">
                Browse
              </LinkButton>
            </div>
          </Empty>
        ) : !rows.length ? (
          <Empty title="No files match" />
        ) : (
          rows.map((f) => {
            const k = facts.get(`${f.folder}/${f.file}`);
            const from = info.sources.content.map((s) => SOURCE_NAMES[s]).join(' or ');
            return (
              <article class="ext-row slim" key={`${f.folder}/${f.file}`}>
                {k ? (
                  <ProjectIcon source={k.source} project={{ id: k.project, title: k.title, has_icon: true }} size={40} />
                ) : (
                  <span class="ext-icon" style={{ width: 40, height: 40 }}>
                    <Package aria-hidden="true" />
                  </span>
                )}
                <div class="ext-row-main">
                  <div class="ext-row-title">
                    {k ? <Link href={`${base}/${k.source}/${k.project}`}>{k.title || f.file}</Link> : <span class="break">{f.file.replace(/\.jar(\.disabled)?$/, '')}</span>}
                    {k ? <span class="faint small break">{k.version}</span> : null}
                    {f.file.endsWith('.disabled') ? <Badge>Disabled</Badge> : !f.loaded ? <Badge kind="warn">Not used by {info.software_label}</Badge> : null}
                  </div>
                  <div class="ext-row-meta">
                    {k ? <SourceTag source={k.source} /> : <span>{checking ? 'Checking' : from && known.data ? `Not found on ${from}` : 'Unknown source'}</span>}
                    <span>{bytes(f.size)}</span>
                    <span class="mono truncate" title={`/${f.folder}/${f.file}`}>
                      {f.folder}/{f.file}
                    </span>
                  </div>
                </div>
                <div class="ext-row-action row">
                  {k?.update && mayUpdate ? (
                    <Button size="sm" title={`Update to ${k.update.number}`} onClick={() => onUpdate({ source: k.source, project: { id: k.project, title: k.title } })}>
                      <ArrowUp /> Update
                    </Button>
                  ) : null}
                  {can('file.delete') ? (
                    <Button size="sm" variant="ghost" icon aria-label={`Remove ${f.file}`} title="Remove" onClick={() => setRemove(f)}>
                      <Trash2 />
                    </Button>
                  ) : null}
                </div>
              </article>
            );
          })
        )}
      </section>
      <ConfirmModal
        open={!!remove}
        onClose={() => setRemove(null)}
        title="Remove file"
        confirmLabel="Remove"
        onConfirm={async () => {
          await ext.remove(id, remove!.folder, remove!.file);
          toast('File removed.');
          files.mutate((l) => (l || []).filter((x) => x !== remove));
          files.reload();
        }}
      >
        <span class="break">{remove?.file}</span> is deleted from the {remove?.folder} folder. Its settings stay on the server.
      </ConfirmModal>
    </>
  );
}

function InstallModal({ base, target, info, files, known, onClose }: { base: string; target: Target; info: ServerInfo; files: InstalledFile[]; known: KnownFile[]; onClose: () => void }) {
  const { id, can } = useServer();
  const { source, project } = target;
  const versions = useVersions(id, 'content', source, project.id);
  const [picked, setPicked] = useState(target.version?.id || '');
  const [deps, setDeps] = useState(true);
  const list = versions.data?.data || [];
  const have = known.find((k) => k.source === source && k.project === project.id && files.some((f) => f.file === k.file && f.loaded));
  const v = list.find((x) => x.id === (picked || versions.data?.meta.recommended)) || target.version;
  const option = (x: Version) => ({ value: x.id, label: `${x.number}${x.channel === 'release' ? '' : ` (${x.channel})`}` });
  const fit = list.filter((x) => x.fits);
  const others = list.filter((x) => !x.fits);
  const there = (d: Dependency) => known.some((k) => k.project === d.project_id) || (source === 'fetch' && files.some((f) => isNamed(f.file, d.name || '')));
  const missing = (v?.dependencies || []).filter((d) => d.required && !there(d));
  const auto = missing.filter((d) => d.project_id || d.version_id);
  const byHand = missing.filter((d) => !d.project_id && !d.version_id);
  const them = byHand.length > 1 ? 'them' : 'it';
  const from = (d: Dependency) => (d.source && d.source !== source ? ` from ${SOURCE_NAMES[d.source]}` : '');
  const same = !!v && have?.version_id === v.id;
  const blocked = !!have && !can('file.delete');

  return (
    <FormModal
      open
      onClose={onClose}
      title={have ? `Change ${project.title}` : `Install ${project.title}`}
      submitLabel={same ? 'Reinstall' : have ? 'Replace' : 'Install'}
      disabled={!v?.file || blocked}
      onSubmit={async () => trackJob(id, await ext.install(id, [{ source, version: v!.id, replaces: have?.file }], deps))}
    >
      {versions.error ? (
        <ErrorBlock error={versions.error} retry={versions.reload} />
      ) : (
        <Select
          label="Version"
          value={v?.id}
          onValue={setPicked}
          disabled={!versions.data}
          placeholder={versions.data ? (v ? undefined : 'Choose a version') : 'Loading versions'}
          options={[...(fit.length ? [{ group: `Fits ${runsOn(info)}`, options: fit.map(option) }] : []), ...(others.length ? [{ group: 'Other versions', options: others.map(option) }] : [])]}
        />
      )}
      <dl class="kv ext-pick">
        <dt>File</dt>
        <dd class="break">{v?.file ? `${v.file.name} (${bytes(v.file.size)})` : v ? 'This version has no file' : '...'}</dd>
        <dt>Minecraft</dt>
        <dd>{v ? gameRange(v.game_versions, info.game_versions) : '...'}</dd>
        <dt>Loaders</dt>
        <dd>{v ? v.loaders.map(loaderLabel).join(', ') || 'Not given' : '...'}</dd>
      </dl>
      {have && !same ? <Alert>Version {have.version} is installed now. The new file takes its place, settings stay.</Alert> : null}
      {blocked ? <Alert kind="warn">You need the permission to delete files to replace this one.</Alert> : null}
      {versions.data && !fit.length ? (
        <Alert kind="warn">Nothing here is made for {runsOn(info)}. It may not load.</Alert>
      ) : v?.fits === false ? (
        <Alert kind="warn">This version is for another loader or Minecraft version. It may not load.</Alert>
      ) : null}
      {auto.length ? <Checkbox checked={deps} onChange={setDeps} label="Also install what it needs" desc={auto.map((d) => (d.name || 'Another project') + from(d)).join(', ')} /> : null}
      {byHand.length ? (
        <Alert kind="warn">
          It also needs <DependencyLinks base={base} items={byHand} />. The panel can't install {them} from {info.sources.content.map((s) => SOURCE_NAMES[s]).join(' or ')}, so add {them} yourself.
        </Alert>
      ) : null}
    </FormModal>
  );
}
