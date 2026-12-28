import { useEffect, useMemo, useState } from 'preact/hooks';
import { Route, Switch } from 'wouter-preact';
import { renderSVG } from 'uqr';
import { Key, Plus, Trash2, ShieldCheck } from 'lucide-preact';
import { account, ApiKey, SshKey } from '@/api/client';
import { user, loadUser } from '@/lib/store';
import { ApiError } from '@/lib/http';
import { toast } from '@/lib/toast';
import { ago, dateTime } from '@/lib/format';
import { useApi, useTitle } from '@/lib/hooks';
import { Alert, Badge, Button, CodeBox, ConfirmModal, Empty, ErrorBlock, FormModal, Input, Loading, Modal, PageHead, Panel, Tabs, Textarea, useForm } from '@/components/ui';
import { ActivityList } from '@/components/ActivityList';
import { PathFade } from '@/components/Shell';

export default function AccountRoutes() {
  return (
    <div class="container narrow">
      <PageHead title="Account" sub={user.value ? `Signed in as ${user.value.username}` : undefined} />
      <Tabs
        items={[
          { href: '/account', label: 'General', exact: true },
          { href: '/account/api', label: 'API keys' },
          { href: '/account/ssh', label: 'SSH keys' },
          { href: '/account/activity', label: 'Activity' },
        ]}
      />
      <PathFade>
      <Switch>
        <Route path="/account" component={General} />
        <Route path="/account/api" component={ApiKeys} />
        <Route path="/account/ssh" component={SshKeys} />
        <Route path="/account/activity">
          <ActivityPage />
        </Route>
      </Switch>
      </PathFade>
    </div>
  );
}

function ActivityPage() {
  useTitle('Account activity');
  return <ActivityList />;
}

function General() {
  useTitle('Account');
  return (
    <div class="stack">
      <div class="grid-2">
        <EmailForm />
        <PasswordForm />
      </div>
      <TwoFactor />
    </div>
  );
}

function EmailForm() {
  const f = useForm({ email: user.value?.email || '', password: '' });
  const onSubmit = f.submit(async (v) => {
    await account.updateEmail(v.email.trim(), v.password);
    await loadUser();
    f.set('password')('');
    toast('Email address updated.');
  });
  return (
    <Panel title="Email address">
      <form class="stack" onSubmit={onSubmit}>
        {f.error && !Object.keys(f.errors).length ? <ErrorBlock error={f.error} /> : null}
        <Input label="Email" type="email" value={f.values.email} onValue={f.set('email')} error={f.errors.email} required autoComplete="email" />
        <Input label="Current password" type="password" value={f.values.password} onValue={f.set('password')} error={f.errors.password} required autoComplete="current-password" />
        <div class="row">
          <Button type="submit" variant="primary" loading={f.busy} class="right">
            Update email
          </Button>
        </div>
      </form>
    </Panel>
  );
}

function PasswordForm() {
  const f = useForm({ current: '', password: '', confirm: '' });
  const onSubmit = f.submit(async (v) => {
    if (v.password !== v.confirm) {
      f.setErrors({ password_confirmation: 'The passwords do not match.' });
      return;
    }
    await account.updatePassword(v.current, v.password, v.confirm);
    toast('Password changed. Other sessions were signed out.');
    f.reset();
  });
  return (
    <Panel title="Password">
      <form class="stack" onSubmit={onSubmit}>
        {f.error && !Object.keys(f.errors).length ? <ErrorBlock error={f.error} /> : null}
        <Input label="Current password" type="password" value={f.values.current} onValue={f.set('current')} error={f.errors.current_password} required autoComplete="current-password" />
        <Input label="New password" type="password" value={f.values.password} onValue={f.set('password')} error={f.errors.password} required autoComplete="new-password" minLength={8} help="At least 8 characters." />
        <Input label="Confirm new password" type="password" value={f.values.confirm} onValue={f.set('confirm')} error={f.errors.password_confirmation} required autoComplete="new-password" />
        <div class="row">
          <Button type="submit" variant="primary" loading={f.busy} class="right">
            Change password
          </Button>
        </div>
      </form>
    </Panel>
  );
}

function TwoFactor() {
  const [enabled, setEnabled] = useState<boolean | undefined>(user.value?.use_totp);
  const [setup, setSetup] = useState<{ image_url_data: string } | null>(null);
  const [probeError, setProbeError] = useState<unknown>(null);
  const [openEnable, setOpenEnable] = useState(false);
  const [openDisable, setOpenDisable] = useState(false);
  const [tokens, setTokens] = useState<string[] | null>(null);

  const probe = async () => {
    try {
      const d = await account.twoFactorSetup();
      setSetup(d);
      setEnabled(false);
      return d;
    } catch (e) {
      if (e instanceof ApiError && e.status === 400) setEnabled(true);
      else setProbeError(e);
      return null;
    }
  };

  useEffect(() => {
    if (enabled === undefined) probe();
  }, []);

  const startEnable = async () => {
    const d = setup ?? (await probe());
    if (d) setOpenEnable(true);
  };

  return (
    <Panel
      title="Two-factor authentication"
      sub="Require a code from an authenticator app when you sign in."
      actions={
        enabled === undefined ? null : enabled ? (
          <Badge kind="ok">Enabled</Badge>
        ) : (
          <Badge>Disabled</Badge>
        )
      }
    >
      <ErrorBlock error={probeError} />
      {enabled === undefined && !probeError ? (
        <Loading />
      ) : (
        <div class="spread">
          <p class="muted small">
            {enabled
              ? 'Your account is protected with an authenticator app. Disabling it makes your account easier to take over.'
              : 'Use an app such as Aegis, 1Password, Google Authenticator or Authy to generate sign-in codes.'}
          </p>
          {enabled ? (
            <Button variant="danger" onClick={() => setOpenDisable(true)}>
              Disable
            </Button>
          ) : (
            <Button variant="primary" onClick={startEnable}>
              <ShieldCheck /> Set up
            </Button>
          )}
        </div>
      )}
      <EnableTwoFactor
        open={openEnable}
        setup={setup}
        onClose={() => setOpenEnable(false)}
        onDone={(t) => {
          setTokens(t);
          setEnabled(true);
          setSetup(null);
          if (user.value) user.value = { ...user.value, use_totp: true };
        }}
      />
      <DisableTwoFactor
        open={openDisable}
        onClose={() => setOpenDisable(false)}
        onDone={() => {
          setEnabled(false);
          if (user.value) user.value = { ...user.value, use_totp: false };
          toast('Two-factor authentication disabled.');
        }}
      />
      <Modal
        open={!!tokens}
        onClose={() => setTokens(null)}
        title="Save your recovery tokens"
        footer={
          <Button variant="primary" onClick={() => setTokens(null)}>
            I saved them
          </Button>
        }
      >
        <div class="stack-sm">
          <Alert kind="warn">These tokens are shown only once. Each one can be used a single time to sign in if you lose your device.</Alert>
          <div class="tokens mono">
            {(tokens || []).map((t) => (
              <span key={t}>{t}</span>
            ))}
          </div>
          <CodeBox text={(tokens || []).join('\n')} />
        </div>
      </Modal>
    </Panel>
  );
}

function EnableTwoFactor({ open, onClose, setup, onDone }: { open: boolean; onClose: () => void; setup: { image_url_data: string } | null; onDone: (tokens: string[]) => void }) {
  const [code, setCode] = useState('');
  const [password, setPassword] = useState('');
  const svg = useMemo(() => (setup ? renderSVG(setup.image_url_data, { border: 2, whiteColor: '#ffffff', blackColor: '#000000' }) : ''), [setup]);
  const secret = useMemo(() => {
    try {
      return setup ? new URL(setup.image_url_data).searchParams.get('secret') || '' : '';
    } catch {
      return '';
    }
  }, [setup]);
  useEffect(() => {
    if (open) {
      setCode('');
      setPassword('');
    }
  }, [open]);
  return (
    <FormModal
      open={open}
      onClose={onClose}
      title="Set up two-factor authentication"
      submitLabel="Enable"
      onSubmit={async () => {
        const tokens = await account.twoFactorEnable(code.trim(), password);
        onDone(tokens);
      }}
    >
      <div class="qr-row">
        <div class="qr" dangerouslySetInnerHTML={{ __html: svg }} aria-label="QR code for your authenticator app" role="img" />
        <div class="stack-sm grow">
          <p class="small muted">Scan the code with your authenticator app, or enter the key by hand.</p>
          {secret ? <CodeBox text={secret} /> : null}
        </div>
      </div>
      <Input label="Code from the app" value={code} onValue={setCode} inputMode="numeric" autoComplete="one-time-code" mono required maxLength={6} />
      <Input label="Current password" type="password" value={password} onValue={setPassword} required autoComplete="current-password" />
    </FormModal>
  );
}

function DisableTwoFactor({ open, onClose, onDone }: { open: boolean; onClose: () => void; onDone: () => void }) {
  const [password, setPassword] = useState('');
  useEffect(() => {
    if (open) setPassword('');
  }, [open]);
  return (
    <FormModal
      open={open}
      onClose={onClose}
      title="Disable two-factor authentication"
      submitLabel="Disable"
      danger
      onSubmit={async () => {
        await account.twoFactorDisable(password);
        onDone();
      }}
    >
      <p class="muted">Enter your password to turn off two-factor authentication.</p>
      <Input label="Current password" type="password" value={password} onValue={setPassword} required autoComplete="current-password" />
    </FormModal>
  );
}

function ApiKeys() {
  useTitle('API keys');
  const { data, error, loading, reload, mutate } = useApi('account:api-keys', account.apiKeys);
  const [creating, setCreating] = useState(false);
  const [desc, setDesc] = useState('');
  const [ips, setIps] = useState('');
  const [secret, setSecret] = useState<string | null>(null);
  const [del, setDel] = useState<ApiKey | null>(null);
  return (
    <Panel
      flush
      title="API keys"
      sub="Keys for the Client API, with the same access as your account."
      actions={
        <Button variant="primary" size="sm" onClick={() => (setDesc(''), setIps(''), setCreating(true))}>
          <Plus /> New key
        </Button>
      }
    >
      <ErrorBlock error={error} retry={reload} />
      {loading && !data ? (
        <Loading />
      ) : !data?.length ? (
        <Empty title="No API keys" icon={<Key />}>
          Create a key to use the Client API from scripts and tools.
        </Empty>
      ) : (
        <div class="table-wrap">
          <table class="table">
            <thead>
              <tr>
                <th>Description</th>
                <th>Identifier</th>
                <th>Last used</th>
                <th>Created</th>
                <th class="shrink" />
              </tr>
            </thead>
            <tbody>
              {data.map((k) => (
                <tr key={k.identifier}>
                  <td>
                    {k.description}
                    {k.allowed_ips?.length ? <div class="faint xs">{k.allowed_ips.join(', ')}</div> : null}
                  </td>
                  <td class="mono">{k.identifier}</td>
                  <td title={dateTime(k.last_used_at)}>{ago(k.last_used_at)}</td>
                  <td>{dateTime(k.created_at)}</td>
                  <td class="shrink">
                    <Button size="sm" variant="ghost" icon aria-label="Delete key" onClick={() => setDel(k)}>
                      <Trash2 />
                    </Button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <FormModal
        open={creating}
        onClose={() => setCreating(false)}
        title="Create API key"
        submitLabel="Create"
        onSubmit={async () => {
          const r = await account.createApiKey(desc.trim(), ips.split(/[\n,]/).map((s) => s.trim()).filter(Boolean));
          mutate((prev) => [...(prev || []), r.key]);
          setSecret(r.secret || r.key.identifier);
        }}
      >
        <Input label="Description" value={desc} onValue={setDesc} required maxLength={500} />
        <Textarea label="Allowed IPs" value={ips} onValue={setIps} mono rows={3} help="One IP or CIDR range per line. Leave empty to allow any address." />
      </FormModal>
      <Modal open={!!secret} onClose={() => setSecret(null)} title="Your new API key" footer={<Button variant="primary" onClick={() => setSecret(null)}>Done</Button>}>
        <div class="stack-sm">
          <Alert kind="warn">Copy the key now. It will not be shown again.</Alert>
          <CodeBox text={secret || ''} />
        </div>
      </Modal>
      <ConfirmModal
        open={!!del}
        onClose={() => setDel(null)}
        title="Delete API key"
        confirmLabel="Delete key"
        onConfirm={async () => {
          await account.deleteApiKey(del!.identifier);
          mutate((prev) => (prev || []).filter((k) => k.identifier !== del!.identifier));
          toast('API key deleted.');
        }}
      >
        Anything using <strong>{del?.description}</strong> will stop working immediately.
      </ConfirmModal>
    </Panel>
  );
}

function SshKeys() {
  useTitle('SSH keys');
  const { data, error, loading, reload, mutate } = useApi('account:ssh-keys', account.sshKeys);
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState('');
  const [key, setKey] = useState('');
  const [del, setDel] = useState<SshKey | null>(null);
  return (
    <Panel
      flush
      title="SSH keys"
      sub="Public keys you can use to sign in to SFTP instead of a password."
      actions={
        <Button variant="primary" size="sm" onClick={() => (setName(''), setKey(''), setAdding(true))}>
          <Plus /> Add key
        </Button>
      }
    >
      <ErrorBlock error={error} retry={reload} />
      {loading && !data ? (
        <Loading />
      ) : !data?.length ? (
        <Empty title="No SSH keys" icon={<Key />} />
      ) : (
        <div class="table-wrap">
          <table class="table">
            <thead>
              <tr>
                <th>Name</th>
                <th>Fingerprint</th>
                <th>Added</th>
                <th class="shrink" />
              </tr>
            </thead>
            <tbody>
              {data.map((k) => (
                <tr key={k.fingerprint}>
                  <td>{k.name}</td>
                  <td class="mono break">{k.fingerprint}</td>
                  <td>{dateTime(k.created_at)}</td>
                  <td class="shrink">
                    <Button size="sm" variant="ghost" icon aria-label="Remove key" onClick={() => setDel(k)}>
                      <Trash2 />
                    </Button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <FormModal
        open={adding}
        onClose={() => setAdding(false)}
        title="Add SSH key"
        submitLabel="Add key"
        size="wide"
        onSubmit={async () => {
          const k = await account.addSshKey(name.trim(), key.trim());
          mutate((prev) => [...(prev || []), k]);
          toast('SSH key added.');
        }}
      >
        <Input label="Name" value={name} onValue={setName} required />
        <Textarea label="Public key" value={key} onValue={setKey} mono rows={5} placeholder="ssh-ed25519 AAAA... you@host" />
      </FormModal>
      <ConfirmModal
        open={!!del}
        onClose={() => setDel(null)}
        title="Remove SSH key"
        confirmLabel="Remove"
        onConfirm={async () => {
          await account.removeSshKey(del!.fingerprint);
          mutate((prev) => (prev || []).filter((k) => k.fingerprint !== del!.fingerprint));
        }}
      >
        <strong>{del?.name}</strong> will no longer be able to sign in to SFTP.
      </ConfirmModal>
    </Panel>
  );
}
