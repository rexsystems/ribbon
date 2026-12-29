import { ComponentChildren } from 'preact';
import { useState } from 'preact/hooks';
import { ArrowDownToLine, ExternalLink } from 'lucide-preact';
import { ext, Project, ServerInfo, SourceId, SOURCE_NAMES, Version } from '@/api/extensions';
import { useApi, useTitle } from '@/lib/hooks';
import { ago, bytes, cls, dateTime } from '@/lib/format';
import { Badge, Button, Empty, ErrorBlock, PageHead, Panel, SkeletonRows } from '@/components/ui';
import { ChannelBadge, count, DependencyLinks, gameRange, loaderLabel, ProjectBadges, ProjectIcon, SourceTag } from './shared';
import { Markdown } from './Markdown';

type Kind = 'content' | 'modpacks';

export function useProject(server: string, kind: Kind, source: SourceId, id: string) {
  return useApi(`ext:${server}:${kind}:${source}:${id}`, () => ext.project(server, kind, source, id));
}
export function useVersions(server: string, kind: Kind, source: SourceId, id: string) {
  return useApi(`ext:${server}:${kind}:${source}:${id}:versions`, () => ext.versions(server, kind, source, id));
}

type Props = {
  server: string;
  kind: Kind;
  source: SourceId;
  id: string;
  back: { href: string; label: string };
  info: ServerInfo;
  onInstall: (p: Project, v?: Version) => void;
  canInstall: boolean;
};

/** A project's own page: description and versions, with the facts and Install next to them. */
export function ProjectPage({ server, kind, source, id, back, info, onInstall, canInstall }: Props) {
  const { data, error, reload } = useProject(server, kind, source, id);
  const versions = useVersions(server, kind, source, id);
  const [tab, setTab] = useState<'about' | 'versions'>('about');
  const [all, setAll] = useState(false);
  useTitle(data?.project.title);
  if (!data)
    return (
      <>
        <PageHead title={error ? 'Project' : <span class="skeleton ext-title-skel" />} back={back} />
        {error ? (
          <ErrorBlock error={error} retry={reload} />
        ) : (
          <Panel flush>
            <SkeletonRows rows={7} />
          </Panel>
        )}
      </>
    );
  const p = data.project;
  const list = versions.data?.data || [];
  const newest = list.find((v) => v.id === versions.data?.meta.recommended) || list[0];
  const deps = (kind === 'content' && newest?.dependencies) || [];
  const needs = deps.filter((d) => d.required);
  const optional = deps.filter((d) => !d.required);
  const shown = all ? list : list.slice(0, 25);
  const fact = (label: string, value: ComponentChildren) => (
    <>
      <dt>{label}</dt>
      <dd>{value}</dd>
    </>
  );
  return (
    <>
      <PageHead
        back={back}
        title={
          <span class="ext-project-head">
            <ProjectIcon source={source} project={p} size={56} />
            <span>
              {p.title}
              <span class="ext-project-by">
                {p.author ? <span>by {p.author}</span> : null}
                <ProjectBadges project={p} />
              </span>
            </span>
          </span>
        }
        actions={
          canInstall ? (
            <Button variant="primary" onClick={() => onInstall(p)} disabled={!!versions.data && !list.length}>
              <ArrowDownToLine /> Install
            </Button>
          ) : null
        }
      />
      <div class="ext-project">
        <div class="ext-project-main">
          <div class="tabs" role="tablist">
            <button role="tab" aria-selected={tab === 'about'} class={cls(tab === 'about' && 'active')} onClick={() => setTab('about')}>
              About
            </button>
            <button role="tab" aria-selected={tab === 'versions'} class={cls(tab === 'versions' && 'active')} onClick={() => setTab('versions')}>
              Versions{list.length ? <span class="ext-count">{list.length}</span> : null}
            </button>
          </div>
          {tab === 'about' ? (
            <Panel>
              {p.summary ? <p class="ext-summary">{p.summary}</p> : null}
              <Markdown text={data.body} />
            </Panel>
          ) : (
            <Panel flush>
              {versions.error ? (
                <div class="panel-body">
                  <ErrorBlock error={versions.error} retry={versions.reload} />
                </div>
              ) : !versions.data ? (
                <SkeletonRows rows={6} />
              ) : !list.length ? (
                <Empty title="No versions yet" />
              ) : (
                <>
                  {shown.map((v) => (
                    <div class="ext-version" key={v.id}>
                      <div class="grow">
                        <div class="row-wrap">
                          <strong class="break">{v.number}</strong>
                          <ChannelBadge channel={v.channel} />
                          {v.id === versions.data!.meta.recommended ? <Badge kind="ok">{kind === 'content' ? 'Best fit' : 'Newest'}</Badge> : v.fits === false ? <Badge>Doesn't fit this server</Badge> : null}
                        </div>
                        <div class="ext-row-meta">
                          <span>{gameRange(v.game_versions, info.game_versions)}</span>
                          <span class="truncate">{v.loaders.map(loaderLabel).join(', ')}</span>
                          <span title={dateTime(v.published_at)}>{ago(v.published_at)}</span>
                          {v.file ? <span>{bytes(v.file.size)}</span> : null}
                        </div>
                      </div>
                      {canInstall ? (
                        <Button size="sm" disabled={!v.file} onClick={() => onInstall(p, v)}>
                          Install
                        </Button>
                      ) : null}
                    </div>
                  ))}
                  {shown.length < list.length ? (
                    <div class="ext-more">
                      <Button size="sm" variant="ghost" onClick={() => setAll(true)}>
                        Show all {list.length} versions
                      </Button>
                    </div>
                  ) : null}
                </>
              )}
            </Panel>
          )}
        </div>
        <aside>
          <Panel title="Details">
            <dl class="kv ext-facts">
              {fact('Source', <SourceTag source={source} />)}
              {fact('Downloads', p.downloads.toLocaleString())}
              {p.follows ? fact('Followers', count(p.follows)) : null}
              {fact('Updated', <span title={dateTime(p.updated_at)}>{ago(p.updated_at)}</span>)}
              {p.loaders.length ? fact('Loaders', p.loaders.map(loaderLabel).join(', ')) : null}
              {needs.length ? fact('Needs', <DependencyLinks base={back.href} items={needs} />) : null}
              {optional.length ? fact('Works with', <DependencyLinks base={back.href} items={optional} />) : null}
              {p.license ? fact('License', p.license.replace(/^LicenseRef-/, '').replace(/-/g, ' ')) : null}
            </dl>
            <a class="btn block mt" href={p.url} target="_blank" rel="noreferrer">
              View on {SOURCE_NAMES[source]} <ExternalLink />
            </a>
          </Panel>
        </aside>
      </div>
    </>
  );
}
