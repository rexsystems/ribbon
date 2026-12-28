import { useState } from 'preact/hooks';
import { Plus, Trash2, KeyRound } from 'lucide-preact';
import { apiKeys, AppApiKey } from '@/api/admin';
import { useApi, useTitle } from '@/lib/hooks';
import { toast } from '@/lib/toast';
import { ago, dateTime } from '@/lib/format';
import { Alert, Button, CodeBox, ConfirmModal, Empty, ErrorBlock, FormModal, Input, Loading, Modal, PageHead, Panel, Select, Textarea } from '@/components/ui';

export const RESOURCES: [string, string][] = [
  ['r_servers', 'Servers'],
  ['r_nodes', 'Nodes'],
  ['r_allocations', 'Allocations'],
  ['r_users', 'Users'],
  ['r_locations', 'Locations'],
  ['r_nests', 'Nests'],
  ['r_eggs', 'Eggs'],
  ['r_database_hosts', 'Database hosts'],
  ['r_server_databases', 'Server databases'],
];
const LEVELS = [
  { value: 0, label: 'None' },
  { value: 1, label: 'Read' },
  { value: 3, label: 'Read & write' },
];

export default function ApiKeys() {
  useTitle('Application API');
  const { data, error, loading, reload, mutate } = useApi('admin:api-keys', apiKeys.list);
  const [open, setOpen] = useState(false);
  const [memo, setMemo] = useState('');
  const [ips, setIps] = useState('');
  const [perms, setPerms] = useState<Record<string, number>>({});
  const [secret, setSecret] = useState<string | null>(null);
  const [del, setDel] = useState<AppApiKey | null>(null);
  const start = () => {
    setMemo('');
    setIps('');
    setPerms(Object.fromEntries(RESOURCES.map(([k]) => [k, 0])));
    setOpen(true);
  };
  return (
    <div>
      <PageHead
        title="Application API"
        sub="Keys with administrative access to the Application API (ptla_ keys)."
        actions={
          <Button variant="primary" onClick={start}>
            <Plus /> New key
          </Button>
        }
      />
      <ErrorBlock error={error} retry={reload} />
      <Panel flush>
        {loading && !data ? (
          <Loading />
        ) : !data?.length ? (
          <Empty title="No application keys" icon={<KeyRound />} />
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Key</th>
                  <th>Memo</th>
                  <th class="hide-sm">Last used</th>
                  <th class="hide-sm">Created</th>
                  <th class="shrink" />
                </tr>
              </thead>
              <tbody>
                {data.map((k) => (
                  <tr key={k.identifier}>
                    <td class="mono">{k.identifier}</td>
                    <td>{k.memo ?? k.description}</td>
                    <td class="hide-sm">{ago(k.last_used_at)}</td>
                    <td class="hide-sm">{dateTime(k.created_at)}</td>
                    <td class="shrink">
                      <Button size="sm" variant="ghost" icon aria-label="Revoke key" onClick={() => setDel(k)}>
                        <Trash2 />
                      </Button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Panel>
      <FormModal
        open={open}
        onClose={() => setOpen(false)}
        size="wide"
        title="Create application key"
        submitLabel="Create key"
        onSubmit={async () => {
          const r = await apiKeys.create({ memo: memo.trim(), description: memo.trim(), allowed_ips: ips.split(/[\n,]/).map((s) => s.trim()).filter(Boolean), ...perms });
          mutate((p) => [...(p || []), r.key]);
          setSecret(r.secret);
        }}
      >
        <Input label="Description" value={memo} onValue={setMemo} required />
        <div class="form-grid three">
          {RESOURCES.map(([k, label]) => (
            <Select key={k} label={label} value={perms[k] ?? 0} onValue={(v) => setPerms((p) => ({ ...p, [k]: Number(v) }))} options={LEVELS} />
          ))}
        </div>
        <Textarea label="Allowed IPs" value={ips} onValue={setIps} mono rows={2} help="Optional. One IP or CIDR range per line." />
      </FormModal>
      <Modal open={!!secret} onClose={() => setSecret(null)} title="Your new application key" footer={<Button variant="primary" onClick={() => setSecret(null)}>Done</Button>}>
        <div class="stack-sm">
          <Alert kind="warn">Copy the key now. It will not be shown again.</Alert>
          <CodeBox text={secret || ''} />
        </div>
      </Modal>
      <ConfirmModal
        open={!!del}
        onClose={() => setDel(null)}
        title="Revoke key"
        confirmLabel="Revoke"
        onConfirm={async () => {
          await apiKeys.remove(del!.identifier);
          mutate((p) => (p || []).filter((x) => x.identifier !== del!.identifier));
          toast('Key revoked.');
        }}
      >
        Anything using <span class="mono">{del?.identifier}</span> will lose access immediately.
      </ConfirmModal>
    </div>
  );
}
