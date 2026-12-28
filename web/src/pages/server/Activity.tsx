import { useServer } from './context';
import { useTitle } from '@/lib/hooks';
import { PageHead } from '@/components/ui';
import { ActivityList } from '@/components/ActivityList';

export default function Activity() {
  const { id, data } = useServer();
  useTitle(`${data.server.name} · Activity`);
  return (
    <div>
      <PageHead title="Activity" sub="Actions taken on this server by users and the API." />
      <ActivityList server={id} />
    </div>
  );
}
