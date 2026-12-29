import { useState } from 'preact/hooks';
import { Blocks, Boxes, Layers, SlidersHorizontal, Sparkles, UsersRound } from 'lucide-preact';
import { adminExtensions as api, Extension, SourceId } from '@/api/extensions';
import { invalidate, useApi, useTitle } from '@/lib/hooks';
import { cls } from '@/lib/format';
import { toast } from '@/lib/toast';
import { loadConfig } from '@/lib/store';
import { Alert, ErrorBlock, LinkButton, PageHead, Panel, SkeletonRows, Switch } from '@/components/ui';
import { SourceMark } from '@/pages/server/ext/shared';

const ICONS: Record<Extension['id'], any> = { content: Blocks, modpacks: Boxes, versions: Layers, properties: SlidersHorizontal, players: UsersRound, assistant: Sparkles };
const SOURCES: { id: SourceId; name: string; text: Record<string, string> }[] = [
  { id: 'fetch', name: 'Fetch', text: { content: 'Plugins and mods from fetch.rexsystems.me.', modpacks: 'Modpacks from fetch.rexsystems.me.' } },
  { id: 'modrinth', name: 'Modrinth', text: { content: 'A large library of plugins and mods.', modpacks: 'A large library of modpacks.' } },
];

export default function Extensions() {
  useTitle('Extensions');
  const { data, error, reload, mutate } = useApi('admin:extensions', api.list);
  const [busy, setBusy] = useState('');

  const update = async (id: string, body: Parameters<typeof api.update>[1]) => {
    setBusy(id);
    // Show the switch in its new place right away, and put it back if saving fails.
    mutate((l) => (l || []).map((e) => (e.id === id ? { ...e, ...body, sources: e.sources ? { ...e.sources, ...body.sources } : undefined } : e)));
    try {
      mutate(await api.update(id, body));
      invalidate('server:');
      invalidate('ext:');
      invalidate('admin:assistant');
      if (id === 'assistant') await loadConfig();
    } catch (e) {
      toast.error(e);
      reload();
    }
    setBusy('');
  };

  return (
    <>
      <PageHead title="Extensions" sub="Extras for Minecraft servers, and an AI assistant. Everything is off until you turn it on." />
      {error && !data ? <ErrorBlock error={error} retry={reload} /> : null}
      {!data && !error ? (
        <Panel flush>
          <SkeletonRows rows={5} height={30} />
        </Panel>
      ) : null}
      {data ? (
        <div class="ext-cards">
          {data.map((e) => {
            const Icon = ICONS[e.id] || Blocks;
            return (
              <section class={cls('panel ext-card', e.enabled && 'on')} key={e.id}>
                <div class="ext-card-head">
                  <span class="ext-card-icon" aria-hidden="true">
                    <Icon />
                  </span>
                  <div class="grow">
                    <h3>{e.name}</h3>
                    <p>{e.description}</p>
                  </div>
                  <Switch checked={e.enabled} disabled={busy === e.id} onChange={(enabled) => update(e.id, { enabled })} label={<span class="sr-only">{e.name}</span>} />
                </div>
                {e.enabled && e.id === 'assistant' ? (
                  <div class="ext-card-body">
                    <LinkButton href="/admin/assistant">Accounts, access and limits</LinkButton>
                  </div>
                ) : null}
                {e.enabled && e.sources ? (
                  <div class="ext-card-body">
                    <div class="ext-card-label">Where to search</div>
                    {SOURCES.map((s) => (
                      <div class="ext-card-source" key={s.id}>
                        <SourceMark source={s.id} />
                        <div class="grow">
                          <div class="label">{s.name}</div>
                          <div class="faint xs">{s.text[e.id]}</div>
                        </div>
                        <Switch checked={e.sources![s.id]} disabled={busy === e.id} onChange={(on) => update(e.id, { sources: { [s.id]: on } })} label={<span class="sr-only">{s.name}</span>} />
                      </div>
                    ))}
                    {!e.sources.fetch && !e.sources.modrinth ? <Alert kind="warn">Turn on at least one source, or there is nothing to install.</Alert> : null}
                  </div>
                ) : null}
              </section>
            );
          })}
        </div>
      ) : null}
      {data ? <p class="faint xs mt">Servers get the Minecraft pages in their menu, under Minecraft. Users need the matching file permissions, like in the file manager. The panel talks to these sites itself, your users' browsers don't.</p> : null}
    </>
  );
}
