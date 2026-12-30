import { useState } from 'preact/hooks';
import { File as FileIcon, Folder, RotateCcw, Trash2 } from 'lucide-preact';
import { files as api, Trash } from '@/api/client';
import { useServer } from '../context';
import { invalidate } from '@/lib/hooks';
import { toast } from '@/lib/toast';
import { ago, bytes, cls, dateTime } from '@/lib/format';
import { basename, dirname } from '@/lib/files';
import { Button, Empty, Modal } from '@/components/ui';

/** What was deleted in the last week: bring it back, or delete it for good. */
export function TrashModal({ open, onClose, trash }: { open: boolean; onClose: () => void; trash: Trash }) {
  const { id, can } = useServer();
  const [busy, setBusy] = useState<string | null>(null);
  const [sure, setSure] = useState(false);
  const run = async (key: string, fn: () => Promise<unknown>) => {
    setBusy(key);
    try {
      await fn();
    } catch (e) {
      toast.error(e);
    } finally {
      setBusy(null);
      setSure(false);
      invalidate(`trash:${id}`);
      invalidate(`files:${id}:`);
    }
  };
  const restore = (entry: string, path: string) =>
    run(entry, async () => {
      const [now] = await api.restoreTrash(id, [entry]);
      toast(!now || now === path ? `${basename(path)} is back in ${dirname(path)}.` : `${basename(path)} is back as ${now}, because there is a new one.`);
    });
  const { entries } = trash;
  return (
    <Modal
      open={open}
      onClose={() => (setSure(false), onClose())}
      title="Trash"
      size="wide"
      footer={
        entries.length && can('file.delete') ? (
          sure ? (
            <>
              <span class="small muted trash-sure">Delete everything in the trash for good?</span>
              <Button onClick={() => setSure(false)}>Cancel</Button>
              <Button variant="danger" solid loading={busy === 'all'} onClick={() => run('all', () => api.emptyTrash(id, null))}>
                Delete for good
              </Button>
            </>
          ) : (
            <Button variant="danger" onClick={() => setSure(true)}>
              <Trash2 /> Empty trash ({bytes(trash.size)})
            </Button>
          )
        ) : undefined
      }
    >
      <p class="small muted">Deleted files stay here for {trash.days} days. They count toward the disk limit, and when space runs out the oldest are deleted first.</p>
      {!entries.length ? (
        <Empty title="The trash is empty" icon={<Trash2 />} />
      ) : (
        <ul class="trash-list">
          {entries.map((e) => {
            const Icon = e.directory ? Folder : FileIcon;
            return (
              <li key={e.id}>
                <span class={cls('file-name', e.directory && 'dir')}>
                  <Icon aria-hidden="true" />
                </span>
                <div class="grow">
                  <div class="truncate" title={e.path}>
                    {basename(e.path)}
                  </div>
                  <div class="xs faint truncate">
                    {dirname(e.path)} · {bytes(e.size)} · <span title={dateTime(e.deleted_at)}>{ago(e.deleted_at)}</span>
                  </div>
                </div>
                {can('file.create') ? (
                  <Button size="sm" loading={busy === e.id} disabled={!!busy} onClick={() => restore(e.id, e.path)}>
                    <RotateCcw /> Restore
                  </Button>
                ) : null}
                {can('file.delete') ? (
                  <Button size="sm" variant="ghost" icon aria-label={`Delete ${basename(e.path)} for good`} title="Delete for good" disabled={!!busy} onClick={() => run(`x${e.id}`, () => api.emptyTrash(id, [e.id]))}>
                    <Trash2 />
                  </Button>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}
    </Modal>
  );
}
