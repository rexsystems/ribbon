import { useState } from 'preact/hooks';
import { ExternalLink } from 'lucide-preact';
import { startup as api } from '@/api/client';
import { useServer } from './context';
import { useTitle } from '@/lib/hooks';
import { user } from '@/lib/store';
import { toast } from '@/lib/toast';
import { Alert, Button, CodeBox, ConfirmModal, ErrorBlock, Input, PageHead, Panel, Textarea, useForm } from '@/components/ui';

export default function Settings() {
  const { id, data, can, mutate } = useServer();
  const s = data.server;
  useTitle(`${s.name} · Settings`);
  const [reinstall, setReinstall] = useState(false);
  const f = useForm({ name: s.name, description: s.description || '' });
  const sftpUser = `${user.value?.username || 'user'}.${s.identifier}`;
  const sftpHost = s.sftp_details.ip;
  const sftpUrl = `sftp://${sftpUser}@${sftpHost}:${s.sftp_details.port}`;

  const onRename = f.submit(async (v) => {
    await api.rename(id, v.name.trim(), v.description);
    mutate((p) => ({ ...p, server: { ...p.server, name: v.name.trim(), description: v.description } }));
    toast('Server details saved.');
  });

  return (
    <div class="stack">
      <PageHead title="Settings" />
      <div class="grid-2">
        {can('file.sftp') ? (
          <Panel title="SFTP" sub="Use any SFTP client with your panel password or an SSH key.">
            <div class="stack-sm">
              <div class="field">
                <span class="label">Server address</span>
                <CodeBox text={`sftp://${sftpHost}:${s.sftp_details.port}`} />
              </div>
              <div class="field">
                <span class="label">Username</span>
                <CodeBox text={sftpUser} />
              </div>
              <div class="row">
                <a class="btn right" href={sftpUrl}>
                  <ExternalLink /> Open in SFTP client
                </a>
              </div>
            </div>
          </Panel>
        ) : null}
        {can('settings.rename') ? (
          <Panel title="Details">
            <form class="stack-sm" onSubmit={onRename}>
              {f.error && !Object.keys(f.errors).length ? <ErrorBlock error={f.error} /> : null}
              <Input label="Server name" value={f.values.name} onValue={f.set('name')} error={f.errors.name} required maxLength={191} />
              <Textarea label="Description" value={f.values.description} onValue={f.set('description')} error={f.errors.description} rows={3} />
              <div class="row">
                <Button type="submit" variant="primary" class="right" loading={f.busy}>
                  Save
                </Button>
              </div>
            </form>
          </Panel>
        ) : null}
        <Panel title="Debug information">
          <dl class="kv">
            <dt>Node</dt>
            <dd>{s.node}</dd>
            <dt>Server ID</dt>
            <dd class="mono">{s.uuid}</dd>
            <dt>Identifier</dt>
            <dd class="mono">{s.identifier}</dd>
            <dt>Image</dt>
            <dd class="mono">{s.docker_image}</dd>
          </dl>
        </Panel>
        {can('settings.reinstall') ? (
          <Panel title="Reinstall server" class="danger-zone">
            <div class="stack-sm">
              <Alert kind="warn">The server is stopped and the egg's install script runs again. Some files may be deleted or changed. Back up first.</Alert>
              <div class="row">
                <Button variant="danger" class="right" onClick={() => setReinstall(true)}>
                  Reinstall server
                </Button>
              </div>
            </div>
          </Panel>
        ) : null}
      </div>
      <ConfirmModal
        open={reinstall}
        onClose={() => setReinstall(false)}
        title="Reinstall server"
        confirmLabel="Reinstall"
        onConfirm={async () => {
          await api.reinstall(id);
          mutate((p) => ({ ...p, server: { ...p.server, status: 'installing' } }));
          toast('Reinstall started.');
        }}
      >
        The server will be stopped and reinstalled. This cannot be undone.
      </ConfirmModal>
    </div>
  );
}
