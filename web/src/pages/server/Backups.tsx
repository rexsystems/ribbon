import { useEffect, useState } from 'preact/hooks';
import { Archive, Plus, MoreHorizontal, Download, RotateCcw, Lock, Unlock, Trash2 } from 'lucide-preact';
import { backups, Backup } from '@/api/client';
import { useServer } from './context';
import { useApi, useTitle } from '@/lib/hooks';
import { toast } from '@/lib/toast';
import { ago, bytes, dateTime } from '@/lib/format';
import { WorkProgress } from '@/components/WorkProgress';
import { Badge, Button, Checkbox, ConfirmModal, Empty, ErrorBlock, FormModal, Input, Loading, Menu, PageHead, Pager, Panel, Textarea, Switch, Alert } from '@/components/ui';

export default function Backups() {
  const { id, data, can, socket } = useServer();
  useTitle(`${data.server.name} · Backups`);
  const [page, setPage] = useState(1);
  const { data: res, error, loading, reload, mutate } = useApi(`backups:${id}:${page}`, () => backups.list(id, page));
  const [creating, setCreating] = useState(false);
  const [restore, setRestore] = useState<Backup | null>(null);
  const [del, setDel] = useState<Backup | null>(null);
  const limit = data.server.feature_limits.backups;
  const total = res?.pagination.total ?? 0;
  const inProgress = res?.items.some((b) => !b.completed_at);
  const restoring = data.server.status === 'restoring_backup';
  const { data: work } = useApi(inProgress ? `backup-work:${id}` : null, () => backups.progress(id), { interval: 1500 });
  const workOn = (b: Backup) => (inProgress ? work?.find((w) => w.kind === 'backup' && w.backup === b.uuid && w.state === 'running') : undefined);

  useEffect(() => socket.on('backup completed', () => reload()), [socket]);
  useEffect(() => {
    if (!inProgress) return;
    const t = setInterval(reload, 5000);
    return () => clearInterval(t);
  }, [inProgress]);

  const update = (b: Backup) => mutate((p) => (p ? { ...p, items: p.items.map((x) => (x.uuid === b.uuid ? b : x)) } : p!));

  return (
    <div>
      <PageHead
        title="Backups"
        sub={`${total} of ${limit} backups used.`}
        actions={
          can('backup.create') ? (
            <Button variant="primary" disabled={total >= limit} onClick={() => setCreating(true)}>
              <Plus /> Create backup
            </Button>
          ) : null
        }
      />
      {/* The panel gives no list during a restore; the banner says how far that is. */}
      {restoring ? null : <ErrorBlock error={error} retry={reload} />}
      <Panel flush>
        {loading && !res ? (
          <Loading />
        ) : restoring && !res ? (
          <Empty title="A backup is being restored" icon={<Archive />}>
            The list is back when the restore ends.
          </Empty>
        ) : !res?.items.length ? (
          <Empty title="No backups" icon={<Archive />}>
            Backups capture the server's files so you can restore them later.
          </Empty>
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th class="num">Size</th>
                  <th class="hide-sm">Created</th>
                  <th class="shrink">Status</th>
                  <th class="shrink" />
                </tr>
              </thead>
              <tbody>
                {res.items.map((b) => (
                  <tr key={b.uuid}>
                    <td>
                      <div class="row">
                        {b.is_locked ? <Lock size={13} class="faint" aria-label="Locked" /> : null}
                        <span>{b.name}</span>
                      </div>
                      {!b.completed_at && workOn(b) ? <WorkProgress work={workOn(b)!} label={`Backup ${b.name}`} /> : null}
                      {b.checksum ? <div class="faint xs mono truncate" style={{ maxWidth: 360 }}>{b.checksum}</div> : null}
                    </td>
                    <td class="num">{b.completed_at ? bytes(b.bytes) : '—'}</td>
                    <td class="hide-sm" title={dateTime(b.created_at)}>
                      {ago(b.created_at)}
                    </td>
                    <td class="shrink">
                      {!b.completed_at ? <Badge kind="warn" dot>In progress</Badge> : b.is_successful ? <Badge kind="ok">Completed</Badge> : <Badge kind="danger">Failed</Badge>}
                    </td>
                    <td class="shrink">
                      {b.completed_at ? (
                        <Menu
                          trigger={({ toggle }) => (
                            <Button size="sm" variant="ghost" icon aria-label={`Actions for ${b.name}`} onClick={toggle}>
                              <MoreHorizontal />
                            </Button>
                          )}
                        >
                          {(close) => (
                            <>
                              {can('backup.download') && b.is_successful ? (
                                <button
                                  onClick={async () => {
                                    close();
                                    try {
                                      window.location.href = await backups.download(id, b.uuid);
                                    } catch (e) {
                                      toast.error(e);
                                    }
                                  }}
                                >
                                  <Download /> Download
                                </button>
                              ) : null}
                              {can('backup.restore') && b.is_successful ? (
                                <button onClick={() => (close(), setRestore(b))}>
                                  <RotateCcw /> Restore
                                </button>
                              ) : null}
                              {can('backup.delete') ? (
                                <button
                                  onClick={async () => {
                                    close();
                                    try {
                                      update(await backups.lock(id, b.uuid));
                                    } catch (e) {
                                      toast.error(e);
                                    }
                                  }}
                                >
                                  {b.is_locked ? <Unlock /> : <Lock />} {b.is_locked ? 'Unlock' : 'Lock'}
                                </button>
                              ) : null}
                              {can('backup.delete') && !b.is_locked ? (
                                <>
                                  <hr />
                                  <button class="danger" onClick={() => (close(), setDel(b))}>
                                    <Trash2 /> Delete
                                  </button>
                                </>
                              ) : null}
                            </>
                          )}
                        </Menu>
                      ) : null}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        {res ? <Pager page={res.pagination.current_page} totalPages={res.pagination.total_pages} onPage={setPage} /> : null}
      </Panel>
      <CreateBackup open={creating} onClose={() => setCreating(false)} onCreated={() => reload()} />
      <RestoreBackup backup={restore} onClose={() => setRestore(null)} />
      <ConfirmModal
        open={!!del}
        onClose={() => setDel(null)}
        title="Delete backup"
        confirmLabel="Delete backup"
        onConfirm={async () => {
          await backups.remove(id, del!.uuid);
          reload();
          toast('Backup deleted.');
        }}
      >
        <strong>{del?.name}</strong> will be deleted permanently.
      </ConfirmModal>
    </div>
  );
}

function CreateBackup({ open, onClose, onCreated }: { open: boolean; onClose: () => void; onCreated: () => void }) {
  const { id, can } = useServer();
  const [name, setName] = useState('');
  const [ignored, setIgnored] = useState('');
  const [locked, setLocked] = useState(false);
  useEffect(() => {
    if (open) {
      setName('');
      setIgnored('');
      setLocked(false);
    }
  }, [open]);
  return (
    <FormModal
      open={open}
      onClose={onClose}
      title="Create backup"
      submitLabel="Start backup"
      onSubmit={async () => {
        await backups.create(id, { name: name.trim() || undefined, ignored: ignored.trim() || undefined, is_locked: locked });
        toast('Backup started.');
        onCreated();
      }}
    >
      <Input label="Name" value={name} onValue={setName} placeholder="Defaults to the current date and time" />
      <Textarea label="Ignored files and folders" value={ignored} onValue={setIgnored} mono rows={4} help="One pattern per line, like .gitignore. A .pteroignore file in the root is used when this is empty." />
      {can('backup.delete') ? <Checkbox checked={locked} onChange={setLocked} label="Lock this backup" desc="Locked backups cannot be deleted until they are unlocked." /> : null}
    </FormModal>
  );
}

function RestoreBackup({ backup, onClose }: { backup: Backup | null; onClose: () => void }) {
  const { id, reload } = useServer();
  const [truncate, setTruncate] = useState(false);
  useEffect(() => {
    if (backup) setTruncate(false);
  }, [backup]);
  return (
    <FormModal
      open={!!backup}
      onClose={onClose}
      title="Restore backup"
      submitLabel="Restore"
      danger
      onSubmit={async () => {
        await backups.restore(id, backup!.uuid, truncate);
        toast('Restore started. The server is stopped while it runs.');
        reload();
      }}
    >
      <Alert kind="warn">The server will be stopped while <strong>{backup?.name}</strong> is restored. Files in the backup overwrite existing ones.</Alert>
      <Switch checked={truncate} onChange={setTruncate} label="Delete all files before restoring" />
    </FormModal>
  );
}
