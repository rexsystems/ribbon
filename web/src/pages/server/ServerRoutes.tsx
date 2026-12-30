import { useEffect, useMemo } from 'preact/hooks';
import { Route, Switch, useParams } from 'wouter-preact';
import { Terminal, Folder, Database, CalendarClock, Users, Archive, Network as NetIcon, Rocket, Settings as Cog, History, ExternalLink, Blocks, Boxes, Layers, SlidersHorizontal, UsersRound } from 'lucide-preact';
import { backups, getServer } from '@/api/client';
import { useApi, useInterval, invalidate } from '@/lib/hooks';
import { ServerSocket } from '@/lib/socket';
import { user } from '@/lib/store';
import { lazy } from '@/lib/lazy';
import { Sidebar, ShellMain } from '@/components/Shell';
import { currentServer, notePower } from '@/lib/servers';
import { Alert, ErrorBlock, Loading } from '@/components/ui';
import { stateKind } from '@/components/status';
import { WorkProgress } from '@/components/WorkProgress';
import { ServerContext, makeCan, ServerCtx, useServer } from './context';
import { NotFound } from '@/app';
import Databases from './Databases';
import Schedules, { ScheduleView } from './Schedules';
import SubUsers from './SubUsers';
import Backups from './Backups';
import NetworkPage from './Network';
import Startup from './Startup';
import Settings from './Settings';
import Activity from './Activity';
import Files from './Files';

const Console = lazy(() => import('./Console'));
const FileEditor = lazy(() => import('./FileEditor'));
const ExtensionPage = lazy(() => import('./ext'));
const EXT_ICONS: Record<string, any> = { content: Blocks, modpacks: Boxes, versions: Layers, properties: SlidersHorizontal, players: UsersRound };
const EXT_NEEDS: Record<string, string> = { properties: 'file.read-content', players: 'file.read-content' };

export default function ServerRoutes() {
  const { id } = useParams<{ id: string }>();
  const { data, error, loading, reload, mutate } = useApi(`server:${id}`, () => getServer(id));
  const socket = useMemo(() => new ServerSocket(id), [id]);
  useEffect(() => () => socket.close(), [socket]);
  useEffect(() => {
    if (data) currentServer.value = { id, name: data.server.name };
  }, [id, data?.server.name]);
  useEffect(() => () => void (currentServer.value = null), []);
  const liveState = socket.state.value;
  useEffect(() => notePower(id, liveState), [id, liveState]);

  // Re-fetch server details when the daemon reports install/transfer changes.
  useEffect(() => {
    const offs = ['install completed', 'transfer status', 'backup restore completed'].map((ev) => socket.on(ev, () => invalidate(`server:${id}`)));
    return () => offs.forEach((f) => f());
  }, [socket, id]);

  if (loading && !data) return <Loading label="Loading server" />;
  if (error && !data)
    return (
      <div class="container narrow">
        <ErrorBlock error={error} retry={reload} />
      </div>
    );
  if (!data) return <NotFound />;

  const ctx: ServerCtx = {
    id,
    data,
    reload,
    mutate: (fn) => mutate((prev) => fn(prev!)),
    socket,
    can: makeCan(data.permissions),
  };
  const s = data.server;
  const base = `/server/${id}`;
  const state = socket.state.value;

  return (
    <ServerContext.Provider value={ctx}>
      <div class="shell">
        <Sidebar
          head={
            <div class="sidebar-title">
              <div class="name" title={s.name}>
                {s.name}
              </div>
              <div class="sub">
                <span class={`dot ${stateKind(state) || ''}`} aria-hidden="true" />
                <span class="truncate">{s.node}</span>
              </div>
            </div>
          }
          groups={[
            {
              items: [
                { href: base, label: 'Console', icon: Terminal, exact: true, hidden: !ctx.can('websocket.connect') },
                { href: `${base}/files`, label: 'Files', icon: Folder, hidden: !ctx.can('file.*') },
                { href: `${base}/databases`, label: 'Databases', icon: Database, hidden: !ctx.can('database.*') || s.feature_limits.databases === 0 },
                { href: `${base}/schedules`, label: 'Schedules', icon: CalendarClock, hidden: !ctx.can('schedule.*') },
                { href: `${base}/users`, label: 'Users', icon: Users, hidden: !ctx.can('user.*') },
                { href: `${base}/backups`, label: 'Backups', icon: Archive, hidden: !ctx.can('backup.*') || s.feature_limits.backups === 0 },
                { href: `${base}/network`, label: 'Network', icon: NetIcon, hidden: !ctx.can('allocation.*') },
                { href: `${base}/startup`, label: 'Startup', icon: Rocket, hidden: !ctx.can('startup.*') },
                { href: `${base}/settings`, label: 'Settings', icon: Cog, hidden: !ctx.can(['settings.*', 'file.sftp']) },
                { href: `${base}/activity`, label: 'Activity', icon: History, hidden: !ctx.can('activity.*') },
              ],
            },
            {
              label: 'Minecraft',
              items: data.extensions.map((e) => ({ href: `${base}/${e.id}`, label: e.label, icon: EXT_ICONS[e.id] || Blocks, hidden: !ctx.can(EXT_NEEDS[e.id] || 'file.read') })),
            },
            ...(user.value?.admin
              ? [{ label: 'Admin', items: [{ href: `/admin/servers/${s.internal_id}`, label: 'Manage server', icon: ExternalLink }] }]
              : []),
          ]}
        />
        <ShellMain>
          <ServerBanner />
          <Switch>
            <Route path={base}>
              <Console />
            </Route>
            <Route path={`${base}/files/edit`}>
              <FileEditor />
            </Route>
            <Route path={`${base}/files`}>
              <Files />
            </Route>
            <Route path={`${base}/databases`}>
              <Databases />
            </Route>
            <Route path={`${base}/schedules/:sid`}>{(p: any) => <ScheduleView sid={p.sid} />}</Route>
            <Route path={`${base}/schedules`}>
              <Schedules />
            </Route>
            <Route path={`${base}/users`}>
              <SubUsers />
            </Route>
            <Route path={`${base}/backups`}>
              <Backups />
            </Route>
            <Route path={`${base}/network`}>
              <NetworkPage />
            </Route>
            <Route path={`${base}/startup`}>
              <Startup />
            </Route>
            <Route path={`${base}/settings`}>
              <Settings />
            </Route>
            <Route path={`${base}/activity`}>
              <Activity />
            </Route>
            <Route path={`${base}/:page/*?`}>{(p: any) => (p.page in EXT_ICONS ? <ExtensionPage page={p.page} rest={p['*']} /> : <NotFound />)}</Route>
            <Route>
              <NotFound />
            </Route>
          </Switch>
        </ShellMain>
      </div>
    </ServerContext.Provider>
  );
}

function ServerBanner() {
  const { data } = useServerSafe();
  if (!data) return null;
  const s = data.server;
  if (s.is_suspended || s.status === 'suspended') return <div class="mb"><Alert kind="danger" title="Server suspended">This server is suspended. Contact an administrator for help.</Alert></div>;
  if (s.status === 'installing') return <div class="mb"><Alert kind="warn" title="Installing">The server is being installed. Some features are unavailable until it finishes.</Alert></div>;
  if (s.status === 'install_failed' || s.status === 'reinstall_failed') return <div class="mb"><Alert kind="danger" title="Installation failed">The install script did not finish. Try reinstalling from Settings.</Alert></div>;
  if (s.is_transferring) return <div class="mb"><Alert kind="warn" title="Transferring">This server is moving to another node. It is unavailable until the transfer completes.</Alert></div>;
  if (s.status === 'restoring_backup') return <RestoreBanner />;
  if (s.is_node_under_maintenance) return <div class="mb"><Alert kind="warn" title="Node maintenance">The node running this server is under maintenance.</Alert></div>;
  return null;
}

/** The restore and how far it is. The status is asked for too: the console, which
 *  tells when it ends, can't be opened during a restore. */
function RestoreBanner() {
  const { id, can, reload } = useServer();
  const { data: work } = useApi(can('backup.read') ? `restore-work:${id}` : null, () => backups.progress(id), { interval: 1500 });
  const now = work?.filter((w) => w.kind === 'restore').pop();
  useInterval(reload, now?.state === 'running' ? 15000 : 4000);
  useEffect(
    () => () => {
      invalidate(`backups:${id}`);
      invalidate(`files:${id}:`);
      invalidate(`restore-work:${id}`);
    },
    [id]
  );
  return (
    <div class="mb">
      <Alert kind="warn" title="Restoring backup">
        The server's files are being restored from a backup. It can be used again when this ends.
        {now?.state === 'running' ? <WorkProgress work={now} label="Restore" /> : null}
      </Alert>
    </div>
  );
}

import { useContext } from 'preact/hooks';
function useServerSafe() {
  return useContext(ServerContext) || { data: null as any };
}
