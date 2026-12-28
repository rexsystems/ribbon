import { useEffect, useMemo, useState } from 'preact/hooks';
import { useLocation } from 'wouter-preact';
import { servers as api, AdminUser } from '@/api/admin';
import { useTitle, invalidate } from '@/lib/hooks';
import { ApiError } from '@/lib/http';
import { toast } from '@/lib/toast';
import { Button, Checkbox, ErrorBlock, Input, PageHead, Panel, Select, Textarea } from '@/components/ui';
import { UserPicker, num } from './common';
import { AllocationPicker, ImagePicker, VariableInputs, eggVars, useNestsWithEggs, useNodes } from './shared-server';

export default function ServerCreate() {
  useTitle('New server');
  const [, navigate] = useLocation();
  const nodes = useNodes();
  const nests = useNestsWithEggs();
  const [owner, setOwner] = useState<AdminUser | null>(null);
  const [v, setV] = useState({
    name: '',
    description: '',
    external_id: '',
    start_on_completion: true,
    node: null as number | null,
    allocation: null as number | null,
    additional: [] as number[],
    cpu: '0',
    threads: '',
    memory: '1024',
    swap: '0',
    disk: '5120',
    io: '500',
    oom_disabled: true,
    databases: '0',
    allocations: '0',
    backups: '0',
    nest: null as number | null,
    egg: null as number | null,
    image: '',
    startup: '',
    skip_scripts: false,
  });
  const [env, setEnv] = useState<Record<string, string>>({});
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const set = <K extends keyof typeof v>(k: K) => (x: (typeof v)[K]) => setV((p) => ({ ...p, [k]: x }));

  useEffect(() => {
    if (!v.node && nodes.data?.length) set('node')(nodes.data[0].id);
  }, [nodes.data]);
  useEffect(() => {
    if (!v.nest && nests.data?.length) {
      const first = nests.data.find((n) => n.eggs.length) || nests.data[0];
      setV((p) => ({ ...p, nest: first.nest.id, egg: first.eggs[0]?.id ?? null }));
    }
  }, [nests.data]);

  const nestEntry = nests.data?.find((n) => n.nest.id === v.nest);
  const egg = useMemo(() => nestEntry?.eggs.find((e) => e.id === v.egg), [nestEntry, v.egg]);
  const vars = eggVars(egg);

  // reset egg-dependent fields when the egg changes
  useEffect(() => {
    if (!egg) return;
    setV((p) => ({ ...p, image: Object.values(egg.docker_images || {})[0] || egg.docker_image || '', startup: egg.startup }));
    setEnv(Object.fromEntries(eggVars(egg).map((x) => [x.env_variable, x.default_value ?? ''])));
  }, [egg?.id]);

  const submit = async (e: Event) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    setErrors({});
    try {
      if (!owner) throw new ApiError(422, 'Choose an owner for the server.', [{ code: 'ValidationException', status: '422', detail: 'Choose an owner for the server.', meta: { source_field: 'user' } }]);
      const s = await api.create({
        name: v.name.trim(),
        description: v.description,
        external_id: v.external_id.trim() || null,
        user: owner.id,
        egg: v.egg,
        docker_image: v.image,
        startup: v.startup,
        environment: env,
        skip_scripts: v.skip_scripts,
        oom_disabled: v.oom_disabled,
        start_on_completion: v.start_on_completion,
        limits: { memory: num(v.memory), swap: num(v.swap), disk: num(v.disk), io: num(v.io, 500), cpu: num(v.cpu), threads: v.threads.trim() || null },
        feature_limits: { databases: num(v.databases), allocations: num(v.allocations), backups: num(v.backups) },
        allocation: { default: v.allocation, additional: v.additional },
      });
      invalidate('admin:servers');
      invalidate('admin:node');
      toast('Server created. It is installing now.');
      navigate(`/admin/servers/${s.id}`);
    } catch (err) {
      setError(err);
      if (err instanceof ApiError) setErrors(err.fields);
    } finally {
      setBusy(false);
    }
  };

  return (
    <form onSubmit={submit}>
      <PageHead
        back={{ href: '/admin/servers', label: 'Servers' }}
        title="New server"
        actions={
          <Button type="submit" variant="primary" loading={busy}>
            Create server
          </Button>
        }
      />
      {error ? (
        <div class="mb">
          <ErrorBlock error={error} />
        </div>
      ) : null}
      <div class="stack">
        <Panel title="Details">
          <div class="form-grid">
            <Input label="Name" value={v.name} onValue={set('name')} error={errors.name} required maxLength={191} />
            <UserPicker value={owner?.id ?? null} onChange={setOwner} error={errors.user || errors.owner_id} />
            <Textarea label="Description" value={v.description} onValue={set('description')} error={errors.description} rows={2} fieldClass="full" />
            <Input label="External ID" value={v.external_id} onValue={set('external_id')} error={errors.external_id} mono help="Optional identifier for billing systems." />
            <div class="field" style={{ justifyContent: 'flex-end' }}>
              <Checkbox checked={v.start_on_completion} onChange={set('start_on_completion')} label="Start the server after it installs" />
            </div>
          </div>
        </Panel>
        <div class="grid-2">
          <Panel title="Node and allocations">
            <div class="stack-sm">
              <Select
                label="Node"
                value={v.node ?? ''}
                onValue={(x) => setV((p) => ({ ...p, node: x ? Number(x) : null, allocation: null, additional: [] }))}
                options={(nodes.data || []).map((n) => ({ value: n.id, label: `${n.name} (${n.fqdn})` }))}
                placeholder={nodes.data?.length ? undefined : 'No nodes'}
              />
              <AllocationPicker nodeId={v.node} primary={v.allocation} onPrimary={set('allocation')} extra={v.additional} onExtra={set('additional')} errors={errors} />
            </div>
          </Panel>
          <Panel title="Feature limits">
            <div class="form-grid three">
              <Input label="Databases" type="number" min={0} value={v.databases} onValue={set('databases')} error={errors['feature_limits.databases']} />
              <Input label="Allocations" type="number" min={0} value={v.allocations} onValue={set('allocations')} error={errors['feature_limits.allocations']} />
              <Input label="Backups" type="number" min={0} value={v.backups} onValue={set('backups')} error={errors['feature_limits.backups']} />
            </div>
            <p class="faint xs mt-sm">How many databases, extra ports and backups the owner can create.</p>
          </Panel>
        </div>
        <Panel title="Resources">
          <div class="form-grid three">
            <Input label="CPU limit" type="number" min={0} value={v.cpu} onValue={set('cpu')} addon="%" error={errors['limits.cpu']} help="100% is one thread. 0 for unlimited." />
            <Input label="CPU pinning" value={v.threads} onValue={set('threads')} mono placeholder="0-3,6" error={errors['limits.threads']} help="Optional. Restrict to specific threads." />
            <Input label="Block IO weight" type="number" min={10} max={1000} value={v.io} onValue={set('io')} error={errors['limits.io']} help="10 to 1000. Default 500." />
            <Input label="Memory" type="number" min={0} value={v.memory} onValue={set('memory')} addon="MiB" error={errors['limits.memory']} help="0 for unlimited." />
            <Input label="Swap" type="number" min={-1} value={v.swap} onValue={set('swap')} addon="MiB" error={errors['limits.swap']} help="-1 for unlimited, 0 to disable." />
            <Input label="Disk" type="number" min={0} value={v.disk} onValue={set('disk')} addon="MiB" error={errors['limits.disk']} help="0 for unlimited." />
          </div>
          <div class="mt-sm">
            <Checkbox checked={v.oom_disabled} onChange={set('oom_disabled')} label="Disable the OOM killer" desc="When enabled, the process may be killed if it exceeds its memory limit." />
          </div>
        </Panel>
        <Panel title="Nest and egg">
          <div class="stack-sm">
            <div class="form-grid">
              <Select label="Nest" value={v.nest ?? ''} onValue={(x) => {
                const entry = nests.data?.find((n) => n.nest.id === Number(x));
                setV((p) => ({ ...p, nest: Number(x), egg: entry?.eggs[0]?.id ?? null }));
              }} options={(nests.data || []).map((n) => ({ value: n.nest.id, label: n.nest.name }))} />
              <Select label="Egg" value={v.egg ?? ''} onValue={(x) => set('egg')(Number(x))} error={errors.egg} options={(nestEntry?.eggs || []).map((e) => ({ value: e.id, label: e.name }))} placeholder={nestEntry?.eggs.length ? undefined : 'No eggs in this nest'} />
              <ImagePicker egg={egg} value={v.image} onChange={set('image')} error={errors.docker_image} />
              <div class="field" style={{ justifyContent: 'flex-start', paddingTop: 22 }}>
                <Checkbox checked={v.skip_scripts} onChange={set('skip_scripts')} label="Skip the egg install script" />
              </div>
            </div>
            <Textarea label="Startup command" value={v.startup} onValue={set('startup')} error={errors.startup} mono rows={2} help={<>Use <span class="mono">{'{{VARIABLE}}'}</span> for egg variables, plus <span class="mono">{'{{SERVER_MEMORY}}'}</span>, <span class="mono">{'{{SERVER_IP}}'}</span> and <span class="mono">{'{{SERVER_PORT}}'}</span>.</>} />
          </div>
        </Panel>
        <Panel title="Variables">
          <VariableInputs vars={vars} values={env} onChange={(k, x) => setEnv((p) => ({ ...p, [k]: x }))} errors={errors} />
        </Panel>
        <div class="row">
          <Button type="submit" variant="primary" class="right" loading={busy}>
            Create server
          </Button>
        </div>
      </div>
    </form>
  );
}
