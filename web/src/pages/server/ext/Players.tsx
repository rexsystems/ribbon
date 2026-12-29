import { ComponentChildren } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import { Ban, Crown, EllipsisVertical, Plus, UserMinus, UserPlus, X } from 'lucide-preact';
import { Ban as BanEntry, ext, Player } from '@/api/extensions';
import { useApi, useTitle } from '@/lib/hooks';
import { initials } from '@/lib/format';
import { toast } from '@/lib/toast';
import { Alert, Badge, Button, FormModal, Input, Menu, PageHead, Panel, Switch } from '@/components/ui';
import { useServer } from '../context';
import { Head } from './shared';

type Ask = { action: 'ban' | 'kick' | 'ban_ip'; name: string } | null;

export default function Players() {
  const { id, data: server, can, socket } = useServer();
  useTitle(`${server.server.name} · Players`);
  const { data, error, reload } = useApi(`ext:${id}:players`, () => ext.players(id), { interval: 15000 });
  const [ask, setAsk] = useState<Ask>(null);
  const [reason, setReason] = useState('');
  const [busy, setBusy] = useState('');
  const live = socket.state.value;
  useEffect(() => {
    if (live === 'running' || live === 'offline') reload();
  }, [live]);
  if (!data) return <Head title="Players" error={error} reload={reload} />;

  const state = live || data.state;
  const running = state === 'running';
  // Commands while it runs, files while it doesn't: the same split the panel makes.
  const mayEdit = running ? can('control.console') : can('file.create');
  const waiting = !running && state !== 'offline';
  const isOp = (n: string) => data.ops.some((p) => p.name.toLowerCase() === n.toLowerCase());
  const listed = (n: string) => data.whitelist.some((p) => p.name.toLowerCase() === n.toLowerCase());

  const act = async (action: string, name = '', why = '') => {
    setBusy(`${action}:${name}`);
    try {
      await ext.playerAction(id, action, name, why);
      // The server writes its files a moment after it ran the command.
      if (running) await new Promise((r) => setTimeout(r, 900));
      await reload();
      return true;
    } finally {
      setBusy('');
    }
  };
  const quick = (action: string, name = '') => act(action, name).catch(toast.error);
  const x = (action: string, name: string, label: string) =>
    mayEdit ? (
      <Button size="sm" variant="ghost" icon aria-label={`${label} ${name}`} title={label} disabled={waiting} loading={busy === `${action}:${name}`} onClick={() => quick(action, name)}>
        {busy === `${action}:${name}` ? null : <X />}
      </Button>
    ) : null;
  const bans = (list: BanEntry[], key: 'name' | 'ip', undo: string) =>
    list.map((b) => <Person key={b[key]} name={b[key] || '?'} sub={b.reason || 'No reason given'} right={x(undo, b[key] || '', 'Unban')} />);

  return (
    <>
      <PageHead title="Players" sub={running ? 'Changes apply right away.' : state === 'offline' ? 'The server is offline. Changes apply when it starts.' : 'The server is starting or stopping.'} />
      {!mayEdit ? <Alert>You can look at these lists, but you don't have permission to change them.</Alert> : null}
      <div class="stack">
        <Panel title="Online now" flush actions={running && data.online ? <span class="muted small tabular">{data.online.count} of {data.online.max}</span> : null}>
          {running && data.online?.players.length ? (
            <div class="ext-people grid">
              {data.online.players.map((p) => (
                <Person
                  key={p.uuid}
                  name={p.name}
                  sub={isOp(p.name) ? 'Operator' : undefined}
                  right={
                    mayEdit ? (
                      <Menu
                        trigger={({ toggle, open }) => (
                          <Button size="sm" variant="ghost" icon aria-label={`Actions for ${p.name}`} aria-expanded={open} onClick={toggle}>
                            <EllipsisVertical />
                          </Button>
                        )}
                      >
                        {(close) => (
                          <>
                            <button onClick={() => (close(), quick(isOp(p.name) ? 'deop' : 'op', p.name))}>
                              <Crown /> {isOp(p.name) ? 'Remove operator' : 'Make operator'}
                            </button>
                            {listed(p.name) ? null : (
                              <button onClick={() => (close(), quick('whitelist_add', p.name))}>
                                <UserPlus /> Add to whitelist
                              </button>
                            )}
                            <button onClick={() => (close(), setReason(''), setAsk({ action: 'kick', name: p.name }))}>
                              <UserMinus /> Kick
                            </button>
                            <button class="danger" onClick={() => (close(), setReason(''), setAsk({ action: 'ban', name: p.name }))}>
                              <Ban /> Ban
                            </button>
                          </>
                        )}
                      </Menu>
                    ) : null
                  }
                />
              ))}
              {data.online.count > data.online.players.length ? <p class="faint xs ext-people-more">The server only tells {data.online.players.length} of {data.online.count} names.</p> : null}
            </div>
          ) : (
            <p class="ext-none">{waiting ? 'The server is starting or stopping.' : !running ? 'The server is offline.' : data.online ? 'Nobody is online.' : 'The game port is not reachable from the panel, so it cannot see who is online. The lists below still work.'}</p>
          )}
        </Panel>
        <div class="grid-2 ext-lists">
          <List waiting={waiting} title="Whitelist" sub={data.whitelist_enabled ? 'Only these players can join.' : 'Off, everyone can join.'} actions={<Switch checked={data.whitelist_enabled} disabled={!mayEdit || waiting || !!busy} onChange={(on) => quick(on ? 'whitelist_on' : 'whitelist_off')} label={<span class="sr-only">Whitelist</span>} />} known={data.known} onAdd={mayEdit ? (n) => act('whitelist_add', n) : undefined} empty="Nobody is on the whitelist">
            {data.whitelist.map((p) => (
              <Person key={p.uuid} name={p.name} right={x('whitelist_remove', p.name, 'Remove')} />
            ))}
          </List>
          <List waiting={waiting} title="Operators" sub="They can use admin commands in the game." known={data.known} onAdd={mayEdit ? (n) => act('op', n) : undefined} empty="No operators">
            {data.ops.map((p) => (
              <Person key={p.uuid} name={p.name} badge={p.level < 4 ? <Badge>Level {p.level}</Badge> : null} right={x('deop', p.name, 'Remove')} />
            ))}
          </List>
          <List waiting={waiting} title="Banned players" known={data.known} onAdd={mayEdit ? async (name) => (setReason(''), setAsk({ action: 'ban', name })) : undefined} addLabel="Ban" empty="Nobody is banned">
            {bans(data.bans, 'name', 'pardon')}
          </List>
          <List waiting={waiting} title="Banned addresses" placeholder="IP address" onAdd={mayEdit ? async (name) => (setReason(''), setAsk({ action: 'ban_ip', name })) : undefined} addLabel="Ban" empty="No addresses are banned">
            {bans(data.ip_bans, 'ip', 'pardon_ip')}
          </List>
        </div>
      </div>
      <FormModal open={!!ask} onClose={() => setAsk(null)} title={`${ask?.action === 'kick' ? 'Kick' : 'Ban'} ${ask?.name}`} submitLabel={ask?.action === 'kick' ? 'Kick' : 'Ban'} danger onSubmit={() => act(ask!.action, ask!.name, reason)}>
        <Input label="Reason" value={reason} onValue={setReason} maxLength={200} placeholder="Optional" help="The player sees it." />
      </FormModal>
    </>
  );
}

function Person({ name, sub, badge, right }: { name: string; sub?: string; badge?: ComponentChildren; right?: ComponentChildren }) {
  return (
    <div class="ext-person">
      <span class="ext-face" aria-hidden="true">
        {/^[\da-f.:]+$/i.test(name) && /[.:]/.test(name) ? 'IP' : initials(name).slice(0, 1)}
      </span>
      <div class="grow">
        <div class="row">
          <strong class="truncate">{name}</strong>
          {badge}
        </div>
        {sub ? <div class="faint xs truncate" title={sub}>{sub}</div> : null}
      </div>
      {right}
    </div>
  );
}

let listSeq = 0;
function List({ title, waiting, sub, actions, known, onAdd, addLabel = 'Add', placeholder = 'Player name', empty, children }: { title: string; waiting: boolean; sub?: string; actions?: ComponentChildren; known?: Player[]; onAdd?: (name: string) => Promise<unknown>; addLabel?: string; placeholder?: string; empty: string; children: ComponentChildren[] }) {
  const [name, setName] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [listId] = useState(() => `ext-known-${++listSeq}`);
  const add = async (e: Event) => {
    e.preventDefault();
    if (!name.trim() || !onAdd) return;
    setBusy(true);
    setError('');
    try {
      await onAdd(name.trim());
      setName('');
    } catch (err: any) {
      setError(err.message);
    }
    setBusy(false);
  };
  return (
    <Panel title={title} sub={sub} actions={actions} flush>
      {onAdd ? (
        <form class="ext-add" onSubmit={add}>
          <div class="row">
            <input class="input" disabled={waiting} value={name} placeholder={placeholder} aria-label={placeholder} list={known?.length ? listId : undefined} autocomplete="off" spellcheck={false} onInput={(e) => (setName((e.target as HTMLInputElement).value), setError(''))} />
            <Button type="submit" loading={busy} disabled={waiting || !name.trim()}>
              {busy ? null : <Plus />} {addLabel}
            </Button>
          </div>
          {error ? <div class="danger xs mt-sm" role="alert">{error}</div> : null}
          {known?.length ? (
            <datalist id={listId}>
              {known.slice(0, 100).map((p) => (
                <option value={p.name} key={p.uuid} />
              ))}
            </datalist>
          ) : null}
        </form>
      ) : null}
      {children.length ? <div class="ext-people">{children}</div> : <p class="ext-none">{empty}</p>}
    </Panel>
  );
}
