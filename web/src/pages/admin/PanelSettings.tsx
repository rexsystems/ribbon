import { useEffect } from 'preact/hooks';
import { settings as api, PanelSettings as Settings } from '@/api/admin';
import { useApi, useTitle } from '@/lib/hooks';
import { loadConfig } from '@/lib/store';
import { toast } from '@/lib/toast';
import { Button, ErrorBlock, Input, Loading, PageHead, Panel, Select, Switch, useForm } from '@/components/ui';
import { optNum } from './common';

const empty: Settings = {
  app_name: '',
  locale: 'en',
  require_2fa: 0,
  recaptcha_enabled: false,
  recaptcha_site_key: '',
  recaptcha_secret_key: '',
  mail_from_address: '',
  mail_from_name: '',
  eula_auto_accept: false,
  startup_editing: 'code',
  allocation_auto_enabled: false,
  allocation_auto_start: 25565,
  allocation_auto_end: 25665,
  client_allocations_enabled: false,
};

export default function PanelSettings() {
  useTitle('Settings');
  const { data, error, loading, reload } = useApi('admin:settings', api.get);
  const f = useForm<Settings>(empty);
  useEffect(() => {
    if (data) f.setValues({ ...empty, ...data, recaptcha_secret_key: '' });
  }, [data]);
  const v = f.values;

  const onSubmit = f.submit(async (vals) => {
    const start = optNum(vals.allocation_auto_start as any);
    const end = optNum(vals.allocation_auto_end as any);
    // The port range only matters while automatic allocations are on.
    if (vals.allocation_auto_enabled) {
      const errs: Record<string, string> = {};
      if (start === null) errs.allocation_auto_start = 'Set the first port of the range.';
      if (end === null) errs.allocation_auto_end = 'Set the last port of the range.';
      if (Object.keys(errs).length) {
        f.setErrors(errs);
        throw new Error('Set the port range for automatic allocations.');
      }
    }
    const body: Partial<Settings> = { ...vals, require_2fa: Number(vals.require_2fa), allocation_auto_start: start as any, allocation_auto_end: end as any };
    if (!body.recaptcha_secret_key) delete body.recaptcha_secret_key;
    await api.update(body);
    await loadConfig();
    toast('Settings saved.');
    reload();
  });

  if (loading && !data) return <Loading />;
  return (
    <form onSubmit={onSubmit}>
      <PageHead
        title="Settings"
        sub="Panel-wide configuration."
        actions={
          data ? (
            <Button type="submit" variant="primary" loading={f.busy}>
              Save settings
            </Button>
          ) : null
        }
      />
      <ErrorBlock error={error} retry={reload} />
      {f.error && !Object.keys(f.errors).length ? (
        <div class="mb">
          <ErrorBlock error={f.error} />
        </div>
      ) : null}
      {data ? (
        <div class="stack">
          <Panel title="General">
            <div class="form-grid">
              <Input label="Panel name" value={v.app_name} onValue={f.set('app_name')} error={f.errors.app_name} required help="Shown in the header, page titles and emails." />
              <Input label="Default language" value={v.locale} onValue={f.set('locale')} error={f.errors.locale} help="Language code, for example en." />
              <Select
                label="Require two-factor authentication"
                value={v.require_2fa}
                onValue={(x) => f.set('require_2fa')(Number(x))}
                options={[
                  { value: 0, label: 'Not required' },
                  { value: 1, label: 'Admins only' },
                  { value: 2, label: 'All users' },
                ]}
              />
            </div>
          </Panel>
          <Panel title="Mail" sub="SMTP connection details are set in the panel's environment file.">
            <div class="form-grid">
              <Input label="From address" type="email" value={v.mail_from_address} onValue={f.set('mail_from_address')} error={f.errors.mail_from_address} />
              <Input label="From name" value={v.mail_from_name} onValue={f.set('mail_from_name')} error={f.errors.mail_from_name} />
            </div>
          </Panel>
          <Panel title="reCAPTCHA" sub="Protects the sign-in and password reset forms.">
            <div class="stack-sm">
              <Switch checked={!!v.recaptcha_enabled} onChange={f.set('recaptcha_enabled')} label="Enable reCAPTCHA (invisible v2)" />
              <div class="form-grid">
                <Input label="Site key" value={v.recaptcha_site_key} onValue={f.set('recaptcha_site_key')} mono error={f.errors.recaptcha_site_key} />
                <Input label="Secret key" type="password" value={v.recaptcha_secret_key || ''} onValue={f.set('recaptcha_secret_key')} mono placeholder="Unchanged" autoComplete="off" error={f.errors.recaptcha_secret_key} />
              </div>
            </div>
          </Panel>
          <Panel title="Startup command" sub="Who may change how a server starts, besides administrators.">
            <div class="form-grid">
              <Select
                aria-label="Startup command"
                value={v.startup_editing}
                onValue={(x) => f.set('startup_editing')(x as Settings['startup_editing'])}
                options={[
                  { value: 'code', label: 'Users of language servers' },
                  { value: 'all', label: 'Users of every server' },
                  { value: 'off', label: 'Administrators only' },
                ]}
                help="Language servers (Node.js, Python...) run the user's own code anyway. Users need the startup.update permission. The command only ever runs inside the server's container."
              />
            </div>
          </Panel>
          <Panel title="Minecraft" sub="Applies to every server whose egg has the eula feature, each time it starts.">
            <div class="stack-sm">
              <Switch checked={!!v.eula_auto_accept} onChange={f.set('eula_auto_accept')} label="Accept the Minecraft EULA on every server automatically" />
              <p class="faint xs">
                Turning this on means you agree to the{' '}
                <a href="https://aka.ms/MinecraftEULA" target="_blank" rel="noreferrer">
                  Minecraft EULA
                </a>{' '}
                for these servers. When it is off, the console asks the first time a server needs it.
              </p>
            </div>
          </Panel>
          <Panel title="Allocations" sub="Let users add ports to their own servers from the Network page.">
            <div class="stack-sm">
              <Switch checked={!!v.allocation_auto_enabled} onChange={f.set('allocation_auto_enabled')} label="Create allocations automatically when a user adds one" />
              <div class="form-grid">
                <Input label="Port range start" type="number" min={1024} max={65535} value={v.allocation_auto_start ?? ''} onValue={(x) => f.set('allocation_auto_start')(optNum(x) as any)} error={f.errors.allocation_auto_start} placeholder="25565" help={v.allocation_auto_enabled ? undefined : 'Only needed when automatic allocations are on.'} />
                <Input label="Port range end" type="number" min={1024} max={65535} value={v.allocation_auto_end ?? ''} onValue={(x) => f.set('allocation_auto_end')(optNum(x) as any)} error={f.errors.allocation_auto_end} placeholder="25665" />
              </div>
            </div>
          </Panel>
        </div>
      ) : null}
    </form>
  );
}
