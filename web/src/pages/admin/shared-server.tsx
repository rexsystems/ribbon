import { useEffect, useMemo, useState } from 'preact/hooks';
import { nodes as nodesApi, nests as nestsApi, Egg, EggVar } from '@/api/admin';
import { rel } from '@/api/fractal';
import { useApi } from '@/lib/hooks';
import { Input, Select, Checkbox, Loading, Field } from '@/components/ui';

export function useNodes() {
  return useApi('admin:nodes:all', () => nodesApi.all({ include: 'location' }));
}

export function useFreeAllocations(nodeId: number | null) {
  return useApi(nodeId ? `admin:node-free:${nodeId}` : null, async () => {
    const out: any[] = [];
    let page = 1;
    for (;;) {
      const r = await nodesApi.allocations(nodeId!, { page, per_page: 100 });
      out.push(...r.items);
      if (page >= r.pagination.total_pages || page > 30) break;
      page++;
    }
    return out;
  });
}

export function useNestsWithEggs() {
  return useApi('admin:nests:eggs', async () => {
    const list = await nestsApi.all();
    const eggs = await Promise.all(list.map((n) => nestsApi.eggs(n.id, 'variables').catch(() => [] as Egg[])));
    return list.map((n, i) => ({ nest: n, eggs: eggs[i] }));
  });
}

export function eggVars(egg: Egg | undefined): EggVar[] {
  return egg ? rel<EggVar>(egg, 'variables') : [];
}

/** Allocation picker for one node: a primary and optional extra allocations. */
export function AllocationPicker({ nodeId, primary, onPrimary, extra, onExtra, include = [], errors = {}, hidePrimary }: { nodeId: number | null; primary: number | null; onPrimary: (id: number | null) => void; extra: number[]; onExtra: (ids: number[]) => void; include?: number[]; errors?: Record<string, string>; hidePrimary?: boolean }) {
  const { data, loading } = useFreeAllocations(nodeId);
  const free = useMemo(() => (data || []).filter((a) => !a.assigned || include.includes(a.id)), [data, include.join(',')]);
  const byIp = useMemo(() => {
    const m: Record<string, any[]> = {};
    for (const a of free) (m[a.ip] ||= []).push(a);
    return m;
  }, [free]);
  useEffect(() => {
    if (!hidePrimary && primary && data && !free.some((a) => a.id === primary)) onPrimary(null);
  }, [data]);
  if (!nodeId) return <p class="faint small">Pick a node first.</p>;
  if (loading && !data) return <Loading label="Loading allocations" />;
  if (!free.length) return <p class="warn small">This node has no free allocations. Add some on the node's Allocations tab.</p>;
  const label = (a: any) => `${a.alias || a.ip}:${a.port}`;
  return (
    <div class="stack-sm">
      {hidePrimary ? null : <Select
        label="Primary allocation"
        value={primary ?? ''}
        onValue={(v) => onPrimary(v ? Number(v) : null)}
        placeholder="Select an allocation"
        error={errors['allocation.default'] || errors.allocation_id}
        options={Object.entries(byIp).map(([ip, list]) => ({ group: ip, options: list.map((a) => ({ value: a.id, label: label(a) })) }))}
      />}
      <Field label={hidePrimary ? 'Add allocations' : 'Additional allocations'} help={hidePrimary ? 'Free allocations on this node.' : 'Optional extra ports for this server.'}>
        {() => (
          <div class="pick-list" style={{ maxHeight: 140, overflowY: 'auto' }}>
            {free
              .filter((a) => a.id !== primary)
              .slice(0, 200)
              .map((a) => (
                <label class="alloc-pill" key={a.id}>
                  <input type="checkbox" checked={extra.includes(a.id)} onChange={(e) => onExtra((e.target as HTMLInputElement).checked ? [...extra, a.id] : extra.filter((x) => x !== a.id))} />
                  {label(a)}
                </label>
              ))}
          </div>
        )}
      </Field>
    </div>
  );
}

export function VariableInputs({ vars, values, onChange, errors = {} }: { vars: EggVar[]; values: Record<string, string>; onChange: (k: string, v: string) => void; errors?: Record<string, string> }) {
  if (!vars.length) return <p class="faint small">This egg has no variables.</p>;
  return (
    <div class="form-grid">
      {vars.map((v) => {
        const required = v.rules.split('|').includes('required');
        const inRule = v.rules.split('|').find((r) => r.startsWith('in:'));
        const err = errors[`environment.${v.env_variable}`];
        const label = (
          <span>
            {v.name} {required ? <span class="danger">*</span> : null}
            {!v.user_viewable ? <span class="badge" style={{ marginLeft: 6 }}>hidden</span> : null}
          </span>
        );
        const help = (
          <>
            <span class="mono">{v.env_variable}</span> · {v.description}
          </>
        );
        return inRule ? (
          <Select key={v.env_variable} label={label} help={help} error={err} value={values[v.env_variable] ?? v.default_value} onValue={(x) => onChange(v.env_variable, x)} options={inRule.slice(3).split(',').map((o) => ({ value: o, label: o }))} />
        ) : (
          <Input key={v.env_variable} label={label} help={help} error={err} mono value={values[v.env_variable] ?? v.default_value ?? ''} onValue={(x) => onChange(v.env_variable, x)} placeholder={v.default_value} />
        );
      })}
    </div>
  );
}

export function ImagePicker({ egg, value, onChange, error }: { egg?: Egg; value: string; onChange: (v: string) => void; error?: string }) {
  const images = Object.entries(egg?.docker_images || {});
  const custom = !images.some(([, v]) => v === value);
  const [useCustom, setUseCustom] = useState(custom && !!value);
  useEffect(() => setUseCustom(!images.some(([, v]) => v === value) && !!value), [egg?.id]);
  return (
    <div class="stack-sm">
      {images.length && !useCustom ? (
        <Select label="Docker image" value={value} onValue={onChange} error={error} options={images.map(([k, v]) => ({ value: v, label: `${k} (${v})` }))} />
      ) : (
        <Input label="Docker image" value={value} onValue={onChange} error={error} mono required placeholder="ghcr.io/pterodactyl/yolks:java_21" />
      )}
      {images.length ? <Checkbox checked={useCustom} onChange={(c) => (setUseCustom(c), !c && images[0] && onChange(images[0][1]))} label="Use a custom image" /> : null}
    </div>
  );
}
