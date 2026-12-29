import { useEffect, useRef, useState } from 'preact/hooks';
import { Link } from 'wouter-preact';
import { updates, nodes as nodesApi, UpdateInfo } from '@/api/admin';
import { useApi, useTitle } from '@/lib/hooks';
import { toast } from '@/lib/toast';
import { pageVersion } from '@/lib/store';
import { Alert, Badge, Button, CodeBox, ConfirmModal, Empty, ErrorBlock, LinkButton, Loading, PageHead, Panel } from '@/components/ui';
import { useNodeHealth } from './Overview';

/** Compares dotted versions (`0.1.10` > `0.1.9`); prerelease tags count as older. */
export function newer(a?: string | null, b?: string | null): boolean {
  if (!a || !b) return false;
  const parse = (v: string) => {
    const [core, pre] = v.replace(/^v/, '').split('-', 2);
    return { n: core.split('.').map((x) => parseInt(x, 10) || 0), pre: pre ?? '' };
  };
  const x = parse(a);
  const y = parse(b);
  for (let i = 0; i < 3; i++) {
    if ((x.n[i] ?? 0) !== (y.n[i] ?? 0)) return (x.n[i] ?? 0) > (y.n[i] ?? 0);
  }
  if (x.pre === y.pre) return false;
  if (!x.pre) return true;
  if (!y.pre) return false;
  return x.pre > y.pre;
}

function when(iso?: string | null) {
  if (!iso) return '—';
  const d = new Date(iso);
  return isNaN(d.getTime()) ? iso : d.toLocaleString();
}

export function UpdateBanner() {
  const info = useApi('admin:update', updates.get);
  const c = info.data?.check;
  if (!c?.update_available) return null;
  return (
    <Alert
      kind="info"
      title={`Ribbon ${c.latest} is available`}
      action={
        <LinkButton href="/admin/updates" size="sm">
          See what's new
        </LinkButton>
      }
    >
      This panel is on {info.data?.current}.
    </Alert>
  );
}

export default function Updates() {
  useTitle('Updates');
  const info = useApi('admin:update', updates.get);
  const [data, setData] = useState<UpdateInfo | undefined>(undefined);
  const [checking, setChecking] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const nodeList = useApi('admin:nodes:all', () => nodesApi.all());
  const health = useNodeHealth(nodeList.data);
  const d = data ?? info.data;
  const c = d?.check;
  const st = d?.status;
  const busy = st && (st.state === 'queued' || st.state === 'running') && st.updated_at && Date.now() - new Date(st.updated_at).getTime() < 10 * 60 * 1000;

  // While an update runs, poll; the panel restarts in the middle, so errors are expected.
  useEffect(() => {
    if (!busy) return;
    const t = setInterval(() => {
      updates
        .get()
        .then((x) => setData(x))
        .catch(() => undefined);
    }, 3000);
    return () => clearInterval(t);
  }, [busy]);

  const finished = st?.state === 'done' && st.version && d?.current === st.version && !!pageVersion && pageVersion !== st.version;

  // A panel that just restarted (after an update) hasn't asked GitHub yet:
  // ask once, quietly, so the release fields aren't empty.
  const autoChecked = useRef(false);
  useEffect(() => {
    if (!d || autoChecked.current || busy || (c?.checked_at && c.latest)) return;
    autoChecked.current = true;
    updates
      .check()
      .then((x) => setData(x))
      .catch(() => undefined);
  }, [d, busy]);

  const check = async () => {
    setChecking(true);
    try {
      const x = await updates.check();
      setData(x);
      if (x.check?.error) toast(x.check.error, 'danger', 6500);
      else toast(x.check?.update_available ? `Ribbon ${x.check.latest} is available` : "You're up to date");
    } catch (e) {
      toast.error(e);
    } finally {
      setChecking(false);
    }
  };

  const start = async () => {
    const x = await updates.start(c?.latest ?? undefined);
    setData(x);
    toast('Update started. The panel restarts when it is done.');
  };

  if (info.loading && !d) return <Loading />;
  if (info.error && !d) return <ErrorBlock error={info.error} retry={info.reload} />;
  if (!d) return null;

  return (
    <div>
      <PageHead
        title="Updates"
        sub={`Releases from github.com/${d.repository}`}
        actions={
          <Button onClick={check} loading={checking}>
            Check now
          </Button>
        }
      />

      <div class="stack mb">
      {st && st.state !== 'done' ? (
        <Alert kind={st.state === 'failed' ? 'danger' : 'info'} title={st.state === 'failed' ? 'The last update failed' : 'Updating'}>
          {st.message}
          {st.updated_at ? <span class="faint"> · {when(st.updated_at)}</span> : null}
        </Alert>
      ) : null}
      {finished ? (
        <Alert
          kind="ok"
          title={`Updated to ${st?.version}`}
          action={
            <Button size="sm" onClick={() => location.reload()}>
              Reload
            </Button>
          }
        >
          Reload the page to load the new interface.
        </Alert>
      ) : null}
      </div>

      <Panel title="Panel">
        <div class="panel-body stack">
          <div class="kv-grid">
            <div>
              <div class="faint small">Installed</div>
              <div class="mono">
                {d.current}
                {d.commit ? <span class="faint"> ({d.commit.slice(0, 7)})</span> : null}
              </div>
            </div>
            <div>
              <div class="faint small">Newest release</div>
              <div class="mono">
                {c?.latest ?? '—'} {c?.update_available ? <Badge kind="accent">New</Badge> : c?.latest ? <Badge kind="ok">Up to date</Badge> : null}
              </div>
            </div>
            <div>
              <div class="faint small">Published</div>
              <div>{when(c?.published_at)}</div>
            </div>
            <div>
              <div class="faint small">Last checked</div>
              <div>{when(c?.checked_at)}</div>
            </div>
          </div>
          {c?.error ? <Alert kind="warn" title="Couldn't check for updates">{c.error}</Alert> : null}
          {c?.update_available ? (
            d.self_update.available ? (
              <div class="row-wrap">
                <Button variant="primary" onClick={() => setConfirm(true)} disabled={!!busy}>
                  Update to {c.latest}
                </Button>
                {c.release_url ? (
                  <a href={c.release_url} target="_blank" rel="noreferrer noopener">
                    Release notes on GitHub
                  </a>
                ) : null}
              </div>
            ) : (
              <div class="stack">
                <Alert kind="info" title="Run the update in a terminal">
                  {d.self_update.reason} On the panel's machine, run:
                </Alert>
                <CodeBox text={d.commands.panel} />
              </div>
            )
          ) : null}
          {c?.update_available && c.notes ? (
            <details>
              <summary>What's new in {c.latest}</summary>
              <pre class="small" style={{ whiteSpace: 'pre-wrap' }}>{c.notes}</pre>
            </details>
          ) : null}
          <p class="faint small">
            Updates download the release for this machine ({d.arch}), check it against the release's SHA256SUMS and keep the old binary as <span class="mono">ribbon.old</span>. From a terminal, as root: <span class="mono">ribbon update</span> (or <span class="mono">ribbon update --check</span> to only look).
          </p>
        </div>
      </Panel>

      <div class="section-title">Nodes</div>
      <Panel flush>
        {nodeList.loading && !nodeList.data ? (
          <Loading />
        ) : !nodeList.data?.length ? (
          <Empty title="No nodes yet" />
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Node</th>
                  <th>Version</th>
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {nodeList.data.map((n) => {
                  const h = health[n.id];
                  const v = h && typeof h === 'object' && h.online !== false ? h.version : undefined;
                  const outdated = c?.latest && v && newer(c.latest, v);
                  return (
                    <tr key={n.id}>
                      <td>
                        <Link href={`/admin/nodes/${n.id}`} class="cell-link">
                          {n.name}
                        </Link>
                        <div class="faint xs mono">{n.fqdn}</div>
                      </td>
                      <td class="mono">{h === undefined ? 'Checking' : v ?? 'Offline'}</td>
                      <td>{outdated ? <Badge kind="warn">Update available</Badge> : v && c?.latest ? <Badge kind="ok">Up to date</Badge> : null}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </Panel>
      <p class="faint small mt">
        Update a node on its machine, as root, with <span class="mono">{d.commands.wings}</span>. Servers keep running while ribbon-wings restarts.
      </p>

      <ConfirmModal open={confirm} onClose={() => setConfirm(false)} title={`Update Ribbon to ${c?.latest}?`} confirmLabel="Update" danger={false} onConfirm={start}>
        The panel downloads and checks the new release, then restarts. That takes a few seconds; open pages reconnect by themselves.
      </ConfirmModal>
    </div>
  );
}
