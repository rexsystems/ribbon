import { useServer } from '../context';
import { NotFound } from '@/app';
import Content from './Content';
import Modpacks from './Modpacks';
import Versions from './Versions';
import Properties from './Properties';
import Players from './Players';
import { JobDock } from './shared';

const PAGES: Record<string, any> = { content: Content, modpacks: Modpacks, versions: Versions, properties: Properties, players: Players };

/** Extension pages of a server, `rest` is the path after the page's own part. */
export default function ExtensionPage({ page, rest }: { page: string; rest?: string }) {
  const { id, data } = useServer();
  const Page = data.extensions.some((e) => e.id === page) ? PAGES[page] : null;
  if (!Page) return <NotFound />;
  return (
    <div class="ext">
      <Page key={id} base={`/server/${id}/${page}`} rest={(rest || '').split('/').filter(Boolean)} />
      <JobDock />
    </div>
  );
}
