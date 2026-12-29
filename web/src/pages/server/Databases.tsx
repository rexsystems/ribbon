import { useState } from 'preact/hooks';
import { Database as DbIcon, Plus, RotateCw, Trash2, Eye } from 'lucide-preact';
import { databases, Database } from '@/api/client';
import { useServer } from './context';
import { useApi, useTitle } from '@/lib/hooks';
import { toast } from '@/lib/toast';
import { Button, CodeBox, ConfirmModal, CopyText, Empty, ErrorBlock, FormModal, Input, Loading, Modal, PageHead, Panel } from '@/components/ui';

export default function Databases() {
  const { id, data, can } = useServer();
  useTitle(`${data.server.name} · Databases`);
  const { data: list, error, loading, reload, mutate } = useApi(`dbs:${id}`, () => databases.list(id));
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState('');
  const [remote, setRemote] = useState('%');
  const [view, setView] = useState<Database | null>(null);
  const [del, setDel] = useState<Database | null>(null);
  const limit = data.server.feature_limits.databases;
  const count = list?.length ?? 0;

  return (
    <div>
      <PageHead
        title="Databases"
        sub={`${count} of ${limit || 'unlimited'} databases used.`}
        actions={
          can('database.create') ? (
            <Button variant="primary" disabled={!!limit && count >= limit} onClick={() => (setName(''), setRemote('%'), setCreating(true))}>
              <Plus /> New database
            </Button>
          ) : null
        }
      />
      <ErrorBlock error={error} retry={reload} />
      <Panel flush>
        {loading && !list ? (
          <Loading />
        ) : !list?.length ? (
          <Empty title="No databases" icon={<DbIcon />}>
            Create a MySQL database for plugins or mods that need one.
          </Empty>
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Username</th>
                  <th class="hide-sm">Endpoint</th>
                  <th class="hide-sm">Connections from</th>
                  <th class="shrink" />
                </tr>
              </thead>
              <tbody>
                {list.map((d) => (
                  <tr key={d.id}>
                    <td class="mono">{d.name}</td>
                    <td class="mono">{d.username}</td>
                    <td class="mono hide-sm">
                      <CopyText text={`${d.host.address}:${d.host.port}`} />
                    </td>
                    <td class="mono hide-sm">{d.connections_from}</td>
                    <td class="shrink">
                      <div class="actions">
                        <Button size="sm" variant="ghost" icon aria-label="Connection details" title="Connection details" onClick={() => setView(d)}>
                          <Eye />
                        </Button>
                        {can('database.delete') ? (
                          <Button size="sm" variant="ghost" icon aria-label="Delete database" title="Delete" onClick={() => setDel(d)}>
                            <Trash2 />
                          </Button>
                        ) : null}
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Panel>
      <FormModal
        open={creating}
        onClose={() => setCreating(false)}
        title="New database"
        submitLabel="Create"
        onSubmit={async () => {
          const d = await databases.create(id, name.trim(), remote.trim() || '%');
          mutate((prev) => [...(prev || []), d]);
          setView(d);
        }}
      >
        <Input label="Database name" value={name} onValue={setName} required mono help="Letters, numbers, dashes, underscores and dots. A server prefix is added automatically." />
        <Input label="Connections from" value={remote} onValue={setRemote} mono help="Where connections are allowed from. % allows any address." />
      </FormModal>
      <DbDetails
        db={view}
        onClose={() => setView(null)}
        canRotate={can('database.update')}
        canSeePassword={can('database.view_password')}
        onRotated={(d) => {
          mutate((prev) => (prev || []).map((x) => (x.id === d.id ? d : x)));
          setView(d);
        }}
      />
      <ConfirmModal
        open={!!del}
        onClose={() => setDel(null)}
        title="Delete database"
        confirmLabel="Delete database"
        requireText={del?.name}
        onConfirm={async () => {
          await databases.remove(id, del!.id);
          mutate((prev) => (prev || []).filter((x) => x.id !== del!.id));
          toast('Database deleted.');
        }}
      >
        All data in <span class="mono">{del?.name}</span> will be lost permanently.
      </ConfirmModal>
    </div>
  );
}

function DbDetails({ db, onClose, canRotate, canSeePassword, onRotated }: { db: Database | null; onClose: () => void; canRotate: boolean; canSeePassword: boolean; onRotated: (d: Database) => void }) {
  const { id } = useServer();
  const [busy, setBusy] = useState(false);
  if (!db) return null;
  const host = `${db.host.address}:${db.host.port}`;
  const jdbc = db.password ? `jdbc:mysql://${db.username}:${encodeURIComponent(db.password)}@${host}/${db.name}` : '';
  return (
    <Modal
      open={!!db}
      onClose={onClose}
      title="Connection details"
      size="wide"
      footer={
        <>
          {canRotate ? (
            <Button
              loading={busy}
              onClick={async () => {
                setBusy(true);
                try {
                  onRotated(await databases.rotate(id, db.id));
                  toast('Password rotated.');
                } catch (e) {
                  toast.error(e);
                } finally {
                  setBusy(false);
                }
              }}
            >
              <RotateCw /> Rotate password
            </Button>
          ) : null}
          <Button variant="primary" onClick={onClose}>
            Done
          </Button>
        </>
      }
    >
      <div class="form-grid">
        <div class="field">
          <span class="label">Endpoint</span>
          <CodeBox text={host} />
        </div>
        <div class="field">
          <span class="label">Database</span>
          <CodeBox text={db.name} />
        </div>
        <div class="field">
          <span class="label">Username</span>
          <CodeBox text={db.username} />
        </div>
        <div class="field">
          <span class="label">Password</span>
          {canSeePassword && db.password ? <CodeBox text={db.password} mask /> : <span class="faint small">Hidden</span>}
        </div>
        {jdbc && canSeePassword ? (
          <div class="field full">
            <span class="label">JDBC connection string</span>
            <CodeBox text={jdbc} mask />
          </div>
        ) : null}
      </div>
    </Modal>
  );
}
