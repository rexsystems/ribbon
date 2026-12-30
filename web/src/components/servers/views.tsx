import { ComponentChildren, VNode } from 'preact';
import { useState } from 'preact/hooks';
import { Link } from 'wouter-preact';
import { History } from 'lucide-preact';
import { Server } from '@/api/client';
import { ago, bytes, cls, dateTime, pct } from '@/lib/format';
import { Look } from '@/lib/look';
import { Live, Sort } from '@/lib/serverlist';
import { CopyText } from '@/components/ui';
import { primaryAddress } from '@/components/CommandPalette';
import { stateKind } from '@/components/status';
import { Body, Facts, isBlocked, isOn, lastPower, ServerCard, Status, Sub, Tile } from './cards';

// The looks of the server list. Which one everybody sees is set in Admin > Theme studio.
export type ServersView = Look['servers'];

/** The server whose details are open, and how to pick another. */
interface Details {
  picked?: Server;
  pick: (s: Server) => void;
}

// ---------- full rows ----------
function ServerRow({ s, live, sort }: { s: Server; live?: Live; sort?: Sort }) {
  return (
    <Link href={`/server/${s.identifier}`} class="sv-row">
      <Tile s={s} live={live} />
      <div class="sv-row-main">
        <div class="srv-name truncate">{s.name}</div>
        <Sub s={s} live={live} />
      </div>
      <div class="sv-row-status">
        <Status s={s} live={live} />
      </div>
      <Body s={s} live={live} />
      <Facts s={s} live={live} n={3} sort={sort} />
    </Link>
  );
}

// ---------- compact ----------
function ServerLine({ s, live }: { s: Server; live?: Live }) {
  const kind = isBlocked(s) ? 'warn' : stateKind(live?.state);
  const address = primaryAddress(s);
  const r = isOn(live) ? live : undefined;
  return (
    <Link href={`/server/${s.identifier}`} class={cls('srv-line', kind && `is-${kind}`)}>
      <span class="srv-name truncate">{s.name}</span>
      <span class="srv-line-address truncate">{address ? <CopyText text={address} /> : <span class="mono">—</span>}</span>
      <span class="srv-line-node truncate">{s.node}</span>
      <span class="srv-line-num tabular" title="CPU">{r ? pct(r.cpu) : '—'}</span>
      <span class="srv-line-num tabular" title="Memory">{r ? bytes(r.memory) : '—'}</span>
      <span class="srv-line-num tabular" title="Disk">{live?.state ? bytes(live.disk) : '—'}</span>
      <span class="srv-line-status"><Status s={s} live={live} /></span>
    </Link>
  );
}

// ---------- list with details ----------
const NAMES = 12;

function Detail({ s, live }: { s: Server; live?: Live }) {
  const p = isOn(live) && !isBlocked(s) ? live?.players : undefined;
  const names = p?.names.slice(0, NAMES) ?? [];
  // A stopped server already says this in place of its graphs.
  const power = isOn(live) && !isBlocked(s) ? live?.power : undefined;
  return (
    <div class="sv-detail">
      <div class="sv-head">
        <Tile s={s} live={live} size="lg" />
        <div class="srv-main">
          <h2 class="truncate">{s.name}</h2>
          <Sub s={s} live={live} />
        </div>
        <Link href={`/server/${s.identifier}`} class="btn primary">
          Open
        </Link>
      </div>
      {s.description ? <p class="sv-desc">{s.description}</p> : null}
      <Body s={s} live={live} />
      <Facts s={s} live={live} n={6} />
      {p && names.length ? (
        <div class="sv-names">
          <span class="srv-stat-label">Playing now</span>
          <div>
            {names.map((n) => (
              <span class="sv-chip truncate" key={n}>{n}</span>
            ))}
            {p.online > names.length ? <span class="sv-chip faint">+{p.online - names.length}</span> : null}
          </div>
        </div>
      ) : null}
      {power ? (
        <div class="sv-last" title={dateTime(power.at)}>
          <History aria-hidden="true" />
          <span class="truncate">{lastPower(power)}</span>
          <span class="faint">{ago(power.at)}</span>
        </div>
      ) : null}
    </div>
  );
}

function PickRow({ s, live, details, inline }: { s: Server; live?: Live; details: Details; inline: boolean }) {
  const on = details.picked?.uuid === s.uuid;
  const r = isOn(live) && !isBlocked(s) ? live : undefined;
  return (
    <>
      <button type="button" class={cls('sv-pick', on && 'on')} aria-pressed={on} onClick={() => details.pick(s)}>
        <Tile s={s} live={live} size="sm" />
        <span class="sv-pick-main">
          <span class="srv-name truncate">{s.name}</span>
          <span class="srv-sub truncate">
            {live?.game}
            {r?.players ? ` · ${r.players.online} playing` : ''}
          </span>
        </span>
        {r ? (
          <span class="sv-pick-num tabular">
            <b>{pct(r.cpu, 0)}</b>
            <span>{bytes(r.memory)}</span>
          </span>
        ) : (
          <Status s={s} live={live} />
        )}
      </button>
      {on && inline ? (
        <div class="sv-inline">
          <Detail s={s} live={live} />
        </div>
      ) : null}
    </>
  );
}

/** Kept while the page is open, so coming back from a server shows the same one. */
let lastPicked: string | undefined;

/** Everything about one of `items` beside the list. The other looks just get their list back. */
export function WithDetails({ on, items, live, children }: { on: boolean; items: Server[]; live: Record<string, Live>; children: (d: Details) => ComponentChildren }) {
  const [uuid, setUuid] = useState(lastPicked);
  const picked = on ? items.find((s) => s.uuid === uuid) ?? items[0] : undefined;
  const list = children({ picked, pick: (s) => setUuid((lastPicked = s.uuid)) });
  return (
    <div class="srv-view">
      {picked ? (
        <div class="sv-split">
          {list}
          <aside class="panel sv-side" aria-label={`About ${picked.name}`}>
            <Detail s={picked} live={live[picked.identifier]} />
          </aside>
        </div>
      ) : (
        list
      )}
    </div>
  );
}

// ---------- any of them ----------
interface ItemsProps {
  items: Server[];
  view: ServersView;
  live: Record<string, Live>;
  few: boolean;
  single: boolean;
  sort?: Sort;
  details: Details;
  /** While arranging: puts each server in something that can be dragged. */
  wrap?: (s: Server, item: VNode) => VNode;
}
export function ServerItems({ items, view, live, few, single, sort, details, wrap: put }: ItemsProps) {
  const wrap = put ?? ((_: Server, item: VNode) => item);
  if (view === 'cards') {
    return <div class={cls('sv-grid', few && 'few', single && 'single')}>{items.map((s) => wrap(s, <ServerCard s={s} live={live[s.identifier]} sort={sort} key={s.uuid} />))}</div>;
  }
  return (
    <div class="panel srv-list">
      {view === 'compact' ? (
        <div class="srv-line srv-line-head" aria-hidden="true">
          <span>Server</span>
          <span class="srv-line-address">Address</span>
          <span class="srv-line-node">Node</span>
          <span class="srv-line-num">CPU</span>
          <span class="srv-line-num">Memory</span>
          <span class="srv-line-num">Disk</span>
          <span class="srv-line-status">Status</span>
        </div>
      ) : null}
      {items.map((s) => {
        const l = live[s.identifier];
        if (view === 'rows') return wrap(s, <ServerRow s={s} live={l} sort={sort} key={s.uuid} />);
        if (view === 'details') return wrap(s, <PickRow s={s} live={l} details={details} inline={!put} key={s.uuid} />);
        return wrap(s, <ServerLine s={s} live={l} key={s.uuid} />);
      })}
    </div>
  );
}

export function Waiting({ view }: { view: ServersView }) {
  const cards = view === 'cards';
  return (
    <div class={cards ? 'sv-grid' : 'panel srv-list'} aria-busy="true" aria-label="Loading servers">
      {[0, 1, 2].map((i) => (
        <div class={cards ? 'panel sv-card' : 'sv-wait'} key={i}>
          <div class={cards ? 'sv-card-in' : undefined}>
            <div class="skeleton" style={{ height: 18, width: `${46 - i * 6}%` }} />
            <div class={cls('skeleton', !cards && 'mt-sm')} style={{ height: cards ? 100 : 12, width: cards ? '100%' : '62%' }} />
          </div>
        </div>
      ))}
    </div>
  );
}
