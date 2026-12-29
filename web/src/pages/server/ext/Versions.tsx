import { useState } from 'preact/hooks';
import { ArrowDownToLine } from 'lucide-preact';
import { ext } from '@/api/extensions';
import { useApi, useTitle } from '@/lib/hooks';
import { ago, cls } from '@/lib/format';
import { Alert, Button, Checkbox, ConfirmModal, ErrorBlock, PageHead, Panel, Select, SkeletonRows, Switch } from '@/components/ui';
import { useServer } from '../context';
import { Head, trackJob } from './shared';

/** Which of two Minecraft versions is older. Snapshots and unknown formats don't compare. */
function older(a: string, b: string): boolean {
  const num = (v: string) => (/^\d+(\.\d+)*$/.test(v) ? v.split('.').map(Number) : null);
  const [x, y] = [num(a), num(b)];
  if (!x || !y) return false;
  for (let i = 0; i < Math.max(x.length, y.length); i++) if ((x[i] || 0) !== (y[i] || 0)) return (x[i] || 0) < (y[i] || 0);
  return false;
}

function buildName(b: { id: string; channel: string }, newest: boolean): string {
  const tags = [newest && 'newest', !['stable', 'recommended', 'default'].includes(b.channel) && b.channel].filter(Boolean);
  return tags.length ? `${b.id} (${tags.join(', ')})` : b.id;
}

export default function Versions() {
  const { id, data: server, can } = useServer();
  useTitle(`${server.server.name} · Version`);
  const { data, error, reload } = useApi(`ext:${id}:software`, () => ext.software(id));
  const [choice, setChoice] = useState('');
  const [picked, setPicked] = useState('');
  const [build, setBuild] = useState('');
  const [previews, setPreviews] = useState(false);
  const [java, setJava] = useState(true);
  const [confirm, setConfirm] = useState(false);

  const current = data?.current;
  const software = choice || data?.software.find((s) => s.id === current?.id)?.id || data?.software[0]?.id || '';
  const name = data?.software.find((s) => s.id === software)?.name || '';
  const list = useApi(software ? `ext:${id}:software:${software}` : null, () => ext.softwareVersions(id, software));
  const shown = (list.data || []).filter((v) => previews || v.stable);
  // Start on the version that is installed: a newer build of it is the safe choice.
  const start = software === current?.id ? current?.version : '';
  const version = (shown.find((v) => v.id === picked) || shown.find((v) => v.id === start) || shown[0])?.id || '';
  const details = useApi(version ? `ext:${id}:software:${software}:${version}` : null, () => ext.builds(id, software, version));

  if (!data || !current) return <Head title="Version" error={error} reload={reload} />;
  const d = details.data;
  const builds = d?.builds || [];
  const b = builds.find((x) => x.id === build) || (software === 'fabric' ? builds.find((x) => x.channel === 'stable') : undefined) || builds[0];
  const now = [current.software, current.version].filter(Boolean).join(' ');
  const next = `${name} ${version}`;
  const mayInstall = can('file.create') && can('file.delete') && !!current.jar;
  const switchJava = !!d?.java.switch_to && d.java.can_switch;
  const down = !!current.version && older(version, current.version);
  const leaves = current.id !== software;
  const pluginsStop = leaves && ['fabric', 'vanilla'].includes(software) && !['fabric', 'vanilla', 'quilt', 'forge', 'neoforge'].includes(current.id);
  const buildLabel = software === 'fabric' ? 'Loader' : 'Build';

  return (
    <>
      <PageHead title="Version" sub={current.version ? `This server runs ${now}${current.build ? `, ${software === 'fabric' && !leaves ? 'loader' : 'build'} ${current.build}` : ''}.` : `This server runs ${current.software}. The exact version shows up after its first start.`} />
      {!current.jar ? (
        <Alert kind="warn" title="The version can't be changed here">
          This server doesn't start from a single jar. Change its version variables on the Startup page and reinstall it.
        </Alert>
      ) : null}
      <div class="stack">
        <Panel title="Software">
          <div class="ext-choices" role="radiogroup" aria-label="Software">
            {data.software.map((s) => (
              <button
                key={s.id}
                type="button"
                role="radio"
                aria-checked={s.id === software}
                class={cls('ext-choice', s.id === software && 'active')}
                onClick={() => {
                  setChoice(s.id);
                  setBuild('');
                }}
              >
                <span class="ext-choice-name">
                  {s.name}
                  {s.id === current.id ? <span class="faint xs">Installed</span> : null}
                </span>
                <span class="ext-choice-desc">{s.description}</span>
              </button>
            ))}
          </div>
        </Panel>
        <Panel title="Version" actions={<Switch checked={previews} onChange={setPreviews} label="Show previews" />}>
          {list.error ? (
            <ErrorBlock error={list.error} retry={list.reload} />
          ) : !list.data ? (
            <SkeletonRows rows={2} />
          ) : (
            <>
              <div class="form-grid">
                <Select
                  label={software === 'velocity' ? 'Velocity version' : 'Minecraft version'}
                  value={version}
                  onValue={(v) => {
                    setPicked(v);
                    setBuild('');
                  }}
                  options={shown.map((v) => ({ value: v.id, label: v.id === current.version && !leaves ? `${v.id} (installed)` : v.id }))}
                />
                {software === 'vanilla' ? null : (
                  <Select
                    label={buildLabel}
                    value={b?.id}
                    onValue={setBuild}
                    disabled={!builds.length}
                    placeholder={d ? undefined : 'Loading'}
                    options={builds.map((x, n) => ({ value: x.id, label: buildName(x, n === 0) }))}
                    help={b?.note ? `${b.note}${b.time ? `, ${ago(b.time)}` : ''}` : undefined}
                  />
                )}
              </div>
              {details.error ? (
                <div class="mt">
                  <ErrorBlock error={details.error} retry={details.reload} />
                </div>
              ) : null}
              <div class="ext-version-foot">
                <div class="grow">
                  {d && !d.java.fits ? (
                    switchJava ? (
                      <Checkbox checked={java} onChange={setJava} label={`Also switch to Java ${d.java.switch_to}`} desc={`${next} doesn't run on Java ${d.java.current}, which the server uses now.`} />
                    ) : (
                      <span class="warn small">
                        {next} doesn't run on Java {d.java.current}. Change the Docker image on the Startup page.
                      </span>
                    )
                  ) : d?.java.current ? (
                    <span class="faint small">Works with the server's Java {d.java.current}.</span>
                  ) : null}
                </div>
                {can('file.create') && can('file.delete') ? (
                  <Button variant="primary" disabled={!mayInstall || !d} onClick={() => setConfirm(true)}>
                    <ArrowDownToLine /> Install {next}
                  </Button>
                ) : null}
              </div>
            </>
          )}
        </Panel>
      </div>
      <ConfirmModal
        open={confirm}
        onClose={() => setConfirm(false)}
        danger={down}
        title={`Install ${next}`}
        confirmLabel="Install"
        onConfirm={async () => trackJob(id, await ext.changeVersion(id, { software, version, build: b?.id, switch_java: switchJava && java }))}
      >
        <p>
          <code>{current.jar}</code> is replaced. Your worlds, plugins and settings stay where they are.
        </p>
        <ul class="ext-warnings">
          {down ? <li class="danger">This is older than {current.version}. Minecraft can't open worlds saved by a newer version, and may damage them.</li> : <li>A world opened in a newer version can't go back to the old one. Make a backup first.</li>}
          {pluginsStop ? <li>{name} doesn't load the plugins you have now.</li> : null}
          {leaves && software === 'folia' ? <li>Only plugins that say they support Folia will load.</li> : null}
        </ul>
      </ConfirmModal>
    </>
  );
}
