import { useEffect, useState } from 'preact/hooks';
import { Link } from 'wouter-preact';
import { ArrowDownToLine, Clock, SearchX } from 'lucide-preact';
import { ext, Project, SearchParams, ServerInfo, SourceId, SOURCE_NAMES } from '@/api/extensions';
import { useDebounced } from '@/lib/hooks';
import { ago, cls } from '@/lib/format';
import { Badge, Button, Empty, ErrorBlock, Pager, SearchInput, Select, SkeletonRows } from '@/components/ui';
import { count, loaderLabel, ProjectBadges, ProjectIcon, SourceSwitch, SourceTag, useSearch } from './shared';

type Filters = { q: string; source: SourceId; loader: string; version: string; sort: string; type: string; page: number };
// Kept while the panel is open, so going back from a project returns to the same results.
const remembered = new Map<string, Filters>();

const LOADERS = {
  plugin: ['paper', 'purpur', 'folia', 'spigot', 'bukkit', 'velocity', 'waterfall', 'bungeecord'],
  mod: ['fabric', 'quilt', 'forge', 'neoforge'],
};

export function Browse({ server, info, kind, base, installed, onInstall }: { server: string; info: ServerInfo; kind: 'content' | 'modpacks'; base: string; installed?: Set<string>; onInstall?: (source: SourceId, p: Project) => void }) {
  const sources = info.sources[kind];
  const key = `${server}:${kind}:${info.software}`;
  const [f, setF] = useState<Filters>(() => {
    const start: Filters = {
      q: '',
      source: sources[0],
      loader: kind === 'content' && info.loaders.length ? 'auto' : 'any',
      version: kind === 'content' && !info.proxy && info.game_version && info.game_versions.includes(info.game_version) ? info.game_version : '',
      sort: 'relevance',
      type: info.content || 'plugin',
      page: 1,
    };
    const old = remembered.get(key);
    return old && sources.includes(old.source) ? old : start;
  });
  useEffect(() => void remembered.set(key, f), [f]);
  const set = (p: Partial<Filters>) => setF((old) => ({ ...old, page: 1, ...p }));

  const q = useDebounced(f.q, 300);
  const params: SearchParams = { source: f.source, q: q.trim(), type: f.type, loader: f.loader === 'any' ? '' : f.loader, version: f.version, sort: f.sort, page: f.page };
  const { data, error, loading, retry } = useSearch(JSON.stringify(params), async (signal) => ({ ...(await ext.search(server, kind, params, signal)), source: params.source }));

  const type = kind === 'modpacks' ? 'mod' : (f.type as 'plugin' | 'mod');
  const loaderOptions = [
    ...(kind === 'content' && info.loaders.length ? [{ value: 'auto', label: `Works on ${info.software_label}` }] : []),
    { value: 'any', label: 'Any loader' },
    ...LOADERS[type].map((l) => ({ value: l, label: loaderLabel(l) })),
  ];
  const filtered = f.loader !== 'any' || !!f.version || !!f.q;
  const other = sources.find((s) => s !== f.source);
  const noun = kind === 'modpacks' ? 'modpacks' : f.type === 'mod' ? 'mods' : 'plugins';

  return (
    <div>
      <div class="ext-toolbar">
        <SourceSwitch sources={sources} value={f.source} onValue={(source) => set({ source })} />
        <SearchInput class="grow" value={f.q} onValue={(v) => set({ q: v })} placeholder={`Search ${noun} on ${SOURCE_NAMES[f.source]}`} />
        <div class="ext-filters">
          {kind === 'content' && !info.content ? (
            <Select
              aria-label="Type"
              value={f.type}
              onValue={(t) => set({ type: t, loader: 'any' })}
              options={[
                { value: 'plugin', label: 'Plugins' },
                { value: 'mod', label: 'Mods' },
              ]}
            />
          ) : null}
          <Select aria-label="Loader" value={f.loader} onValue={(v) => set({ loader: v })} options={loaderOptions} />
          <Select aria-label="Minecraft version" value={f.version} onValue={(v) => set({ version: v })} placeholder="Any version" options={info.game_versions.map((v) => ({ value: v, label: v }))} />
          <Select
            aria-label="Sort by"
            value={f.sort}
            onValue={(v) => set({ sort: v })}
            options={[
              { value: 'relevance', label: 'Best match' },
              { value: 'downloads', label: 'Most downloads' },
              { value: 'follows', label: 'Most followed' },
              { value: 'updated', label: 'Last updated' },
              { value: 'newest', label: 'Newest' },
            ]}
          />
        </div>
      </div>
      {error ? <ErrorBlock error={error} retry={retry} /> : null}
      <section class={cls('panel ext-results', loading && !!data && 'is-loading')} aria-busy={loading}>
        {!data ? (
          loading ? (
            <SkeletonRows rows={8} height={34} />
          ) : (
            <Empty title="Nothing to show" />
          )
        ) : data.data.length ? (
          <>
            {data.data.map((p) => (
              <article class="ext-row" key={p.id}>
                <ProjectIcon source={data.source} project={p} />
                <div class="ext-row-main">
                  <div class="ext-row-title">
                    <Link href={`${base}/${data.source}/${p.slug}`}>{p.title}</Link>
                    <span class="faint small truncate">by {p.author || 'unknown'}</span>
                    {installed?.has(`${data.source}:${p.id}`) ? <Badge kind="ok">Installed</Badge> : null}
                    <ProjectBadges project={p} />
                  </div>
                  <p>{p.summary}</p>
                  <div class="ext-row-meta">
                    <span title={`${p.downloads.toLocaleString()} downloads`}>
                      <ArrowDownToLine aria-hidden="true" /> {count(p.downloads)}
                    </span>
                    <span>
                      <Clock aria-hidden="true" /> {ago(p.updated_at)}
                    </span>
                    <span class="truncate">
                      {p.loaders.slice(0, 5).map(loaderLabel).join(', ')}
                      {p.loaders.length > 5 ? ` +${p.loaders.length - 5}` : ''}
                    </span>
                  </div>
                </div>
                {onInstall ? (
                  <Button size="sm" class="ext-row-action" onClick={() => onInstall(data.source, p)}>
                    {installed?.has(`${data.source}:${p.id}`) ? 'Change' : 'Install'}
                  </Button>
                ) : null}
              </article>
            ))}
            <Pager page={data.meta.page} totalPages={data.meta.pages} total={data.meta.total} onPage={(page) => (setF((o) => ({ ...o, page })), window.scrollTo({ top: 0 }))} />
          </>
        ) : (
          <Empty title={filtered ? `No ${noun} match` : `No ${noun} on ${SOURCE_NAMES[f.source]} yet`} icon={<SearchX aria-hidden="true" />}>
            <div>{filtered ? 'Try other words, another loader or any version.' : 'New ones show up here as soon as they are published.'}</div>
            <div class="row-wrap ext-empty-actions">
              {filtered ? (
                <Button size="sm" onClick={() => set({ q: '', loader: 'any', version: '' })}>
                  Clear filters
                </Button>
              ) : null}
              {other ? (
                <Button size="sm" onClick={() => set({ source: other })}>
                  Look on {SOURCE_NAMES[other]}
                </Button>
              ) : null}
            </div>
          </Empty>
        )}
      </section>
      {sources.length === 1 ? (
        <p class="ext-from faint xs">
          Results from <SourceTag source={sources[0]} />
        </p>
      ) : null}
    </div>
  );
}
