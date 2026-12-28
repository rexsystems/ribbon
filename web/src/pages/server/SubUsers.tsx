import { useEffect, useMemo, useState } from 'preact/hooks';
import { Users as UsersIcon, Plus, Pencil, Trash2, ShieldCheck } from 'lucide-preact';
import { subusers, getPermissions, Subuser, PermissionMap } from '@/api/client';
import { useServer } from './context';
import { useApi, useTitle } from '@/lib/hooks';
import { user } from '@/lib/store';
import { toast } from '@/lib/toast';
import { initials } from '@/lib/format';
import { Badge, Button, Checkbox, ConfirmModal, Empty, ErrorBlock, FormModal, Input, Loading, PageHead, Panel } from '@/components/ui';

export default function SubUsers() {
  const { id, data, can } = useServer();
  useTitle(`${data.server.name} · Users`);
  const { data: list, error, loading, reload, mutate } = useApi(`subusers:${id}`, () => subusers.list(id));
  const perms = useApi('permissions', getPermissions);
  const [edit, setEdit] = useState<Subuser | 'new' | null>(null);
  const [del, setDel] = useState<Subuser | null>(null);
  return (
    <div>
      <PageHead
        title="Users"
        sub="Give other people access to this server with specific permissions."
        actions={
          can('user.create') ? (
            <Button variant="primary" onClick={() => setEdit('new')}>
              <Plus /> Add user
            </Button>
          ) : null
        }
      />
      <ErrorBlock error={error} retry={reload} />
      <Panel flush>
        {loading && !list ? (
          <Loading />
        ) : !list?.length ? (
          <Empty title="No other users" icon={<UsersIcon />}>
            Only the owner can access this server.
          </Empty>
        ) : (
          <ul class="user-list">
            {list.map((u) => (
              <li key={u.uuid}>
                <span class="avatar">{initials(u.username)}</span>
                <div class="grow" style={{ minWidth: 0 }}>
                  <div class="row">
                    <strong class="truncate">{u.username}</strong>
                    {u['2fa_enabled'] ? (
                      <span title="Two-factor enabled" class="ok row" style={{ gap: 3 }}>
                        <ShieldCheck size={13} />
                      </span>
                    ) : null}
                  </div>
                  <div class="faint xs truncate">{u.email}</div>
                </div>
                <Badge>{u.permissions.filter((p) => !p.startsWith('websocket')).length} permissions</Badge>
                <div class="actions">
                  {can('user.update') && u.email !== user.value?.email ? (
                    <Button size="sm" variant="ghost" icon aria-label="Edit permissions" onClick={() => setEdit(u)}>
                      <Pencil />
                    </Button>
                  ) : null}
                  {can('user.delete') && u.email !== user.value?.email ? (
                    <Button size="sm" variant="ghost" icon aria-label="Remove user" onClick={() => setDel(u)}>
                      <Trash2 />
                    </Button>
                  ) : null}
                </div>
              </li>
            ))}
          </ul>
        )}
      </Panel>
      <SubuserForm
        open={edit !== null}
        subuser={edit === 'new' ? undefined : edit || undefined}
        permissions={perms.data}
        onClose={() => setEdit(null)}
        onSaved={(u) => mutate((prev) => (prev || []).some((x) => x.uuid === u.uuid) ? (prev || []).map((x) => (x.uuid === u.uuid ? u : x)) : [...(prev || []), u])}
      />
      <ConfirmModal
        open={!!del}
        onClose={() => setDel(null)}
        title="Remove user"
        confirmLabel="Remove"
        onConfirm={async () => {
          await subusers.remove(id, del!.uuid);
          mutate((prev) => (prev || []).filter((x) => x.uuid !== del!.uuid));
          toast('User removed.');
        }}
      >
        <strong>{del?.username}</strong> will lose access to this server immediately.
      </ConfirmModal>
    </div>
  );
}

function SubuserForm({ open, onClose, subuser, permissions, onSaved }: { open: boolean; onClose: () => void; subuser?: Subuser; permissions?: PermissionMap; onSaved: (u: Subuser) => void }) {
  const { id, data } = useServer();
  const [email, setEmail] = useState('');
  const [sel, setSel] = useState<Set<string>>(new Set());
  useEffect(() => {
    if (!open) return;
    setEmail(subuser?.email ?? '');
    setSel(new Set(subuser?.permissions ?? []));
  }, [open]);
  const mine = data.permissions;
  const canGrant = (p: string) => mine.includes('*') || mine.includes(p);
  const groups = useMemo(() => Object.entries(permissions || {}).filter(([g]) => g !== 'websocket'), [permissions]);
  const toggle = (p: string, on: boolean) =>
    setSel((prev) => {
      const n = new Set(prev);
      on ? n.add(p) : n.delete(p);
      return n;
    });
  return (
    <FormModal
      open={open}
      onClose={onClose}
      size="xwide"
      title={subuser ? `Edit ${subuser.username}` : 'Add user'}
      submitLabel={subuser ? 'Save permissions' : 'Invite user'}
      onSubmit={async () => {
        const u = await subusers.save(id, email.trim(), [...sel].filter((p) => !p.startsWith('websocket')), subuser?.uuid);
        onSaved(u);
        toast(subuser ? 'Permissions updated.' : 'User added.');
      }}
    >
      {!subuser ? <Input label="Email" type="email" value={email} onValue={setEmail} required help="If no account exists for this email, one is created and an invite is sent." /> : null}
      {!permissions ? (
        <Loading label="Loading permissions" />
      ) : (
        <div>
          <div class="spread" style={{ marginBottom: 8 }}>
            <span class="label">Permissions</span>
            <div class="row">
              <Button size="sm" variant="ghost" onClick={() => setSel(new Set(groups.flatMap(([g, d]) => Object.keys(d.keys).map((k) => `${g}.${k}`)).filter(canGrant)))}>
                Select all
              </Button>
              <Button size="sm" variant="ghost" onClick={() => setSel(new Set())}>
                Clear
              </Button>
            </div>
          </div>
          <div class="perm-scroll">
            {groups.map(([group, def]) => {
              const keys = Object.keys(def.keys).map((k) => `${group}.${k}`);
              const all = keys.every((k) => sel.has(k));
              return (
                <div class="perm-group" key={group}>
                  <div class="perm-group-head">
                    <Checkbox
                      checked={all}
                      onChange={(on) => keys.filter(canGrant).forEach((k) => toggle(k, on))}
                      label={<strong style={{ textTransform: 'capitalize' }}>{group}</strong>}
                    />
                    <span class="faint xs grow">{def.description}</span>
                  </div>
                  <div class="perm-group-body">
                    {Object.entries(def.keys).map(([k, desc]) => {
                      const p = `${group}.${k}`;
                      return <Checkbox key={p} checked={sel.has(p)} disabled={!canGrant(p)} onChange={(on) => toggle(p, on)} label={<span class="mono">{k}</span>} desc={desc} />;
                    })}
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      )}
    </FormModal>
  );
}
