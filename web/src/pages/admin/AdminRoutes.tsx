import { Route, Switch } from 'wouter-preact';
import { LayoutDashboard, Settings as Cog, RefreshCw, KeyRound, Database, MapPin, Server, HardDrive, Users, FolderTree, Egg, Palette, Blocks } from 'lucide-preact';
import { Sidebar, ShellMain } from '@/components/Shell';
import { NotFound } from '@/app';
import Overview from './Overview';
import PanelSettings from './PanelSettings';
import Updates from './Updates';
import Extensions from './Extensions';
import Assistant from './Assistant';
import ThemeStudio from './ThemeStudio';
import ApiKeys from './ApiKeys';
import { DatabaseHosts, Locations } from './Simple';
import { NodesList, NodeCreate, NodeView } from './Nodes';
import { ServersList } from './Servers';
import ServerCreate from './ServerCreate';
import ServerView from './ServerView';
import { UsersList, UserEdit } from './Users';
import { MountsList, MountView } from './Mounts';
import { NestsList, NestView, EggView } from './Nests';

export default function AdminRoutes() {
  return (
    <div class="shell">
      <Sidebar
        head={
          <div class="sidebar-title">
            <div class="name">Administration</div>
          </div>
        }
        groups={[
          {
            label: 'Basic',
            items: [
              { href: '/admin', label: 'Overview', icon: LayoutDashboard, exact: true },
              { href: '/admin/settings', label: 'Settings', icon: Cog },
              { href: '/admin/api', label: 'Application API', icon: KeyRound },
              { href: '/admin/updates', label: 'Updates', icon: RefreshCw },
            ],
          },
          {
            label: 'Management',
            items: [
              { href: '/admin/databases', label: 'Databases', icon: Database },
              { href: '/admin/locations', label: 'Locations', icon: MapPin },
              { href: '/admin/nodes', label: 'Nodes', icon: HardDrive },
              { href: '/admin/servers', label: 'Servers', icon: Server },
              { href: '/admin/users', label: 'Users', icon: Users },
            ],
          },
          {
            label: 'Service management',
            items: [
              { href: '/admin/mounts', label: 'Mounts', icon: FolderTree },
              { href: '/admin/nests', label: 'Nests', icon: Egg },
            ],
          },
          {
            label: 'Customization',
            items: [
              { href: '/admin/theme', label: 'Theme studio', icon: Palette },
              { href: '/admin/extensions', label: 'Extensions', icon: Blocks },
            ],
          },
        ]}
      />
      <ShellMain>
        <Switch>
          <Route path="/admin" component={Overview} />
          <Route path="/admin/settings" component={PanelSettings} />
          <Route path="/admin/theme" component={ThemeStudio} />
          <Route path="/admin/api" component={ApiKeys} />
          <Route path="/admin/updates" component={Updates} />
          <Route path="/admin/extensions" component={Extensions} />
          <Route path="/admin/assistant" component={Assistant} />
          <Route path="/admin/databases" component={DatabaseHosts} />
          <Route path="/admin/locations" component={Locations} />
          <Route path="/admin/nodes" component={NodesList} />
          <Route path="/admin/nodes/new" component={NodeCreate} />
          <Route path="/admin/nodes/:id/*?">{(p: any) => <NodeView id={Number(p.id)} />}</Route>
          <Route path="/admin/servers" component={ServersList} />
          <Route path="/admin/servers/new" component={ServerCreate} />
          <Route path="/admin/servers/:id/*?">{(p: any) => <ServerView id={Number(p.id)} />}</Route>
          <Route path="/admin/users" component={UsersList} />
          <Route path="/admin/users/new">
            <UserEdit />
          </Route>
          <Route path="/admin/users/:id">{(p: any) => <UserEdit id={Number(p.id)} />}</Route>
          <Route path="/admin/mounts" component={MountsList} />
          <Route path="/admin/mounts/:id">{(p: any) => <MountView id={Number(p.id)} />}</Route>
          <Route path="/admin/nests" component={NestsList} />
          <Route path="/admin/nests/:nest/eggs/:egg/*?">{(p: any) => <EggView nest={Number(p.nest)} egg={Number(p.egg)} />}</Route>
          <Route path="/admin/nests/:id">{(p: any) => <NestView id={Number(p.id)} />}</Route>
          <Route component={NotFound} />
        </Switch>
      </ShellMain>
    </div>
  );
}
