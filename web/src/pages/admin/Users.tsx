import { useEffect, useState } from 'preact/hooks';
import { Link, useLocation } from 'wouter-preact';
import { Plus, Users as UsersIcon, Trash2 } from 'lucide-preact';
import { users as api, AdminUser } from '@/api/admin';
import { rel } from '@/api/fractal';
import { useApi, useTitle, invalidate } from '@/lib/hooks';
import { user as me } from '@/lib/store';
import { toast } from '@/lib/toast';
import { dateTime, mb } from '@/lib/format';
import { Avatar } from '@/components/Avatar';
import { Badge, Button, ConfirmModal, Empty, ErrorBlock, Input, Loading, PageHead, Pager, Panel, SearchInput, Switch, useForm } from '@/components/ui';
import { useListParams } from './common';

export function UsersList() {
  useTitle('Users');
  const lp = useListParams();
  const field = lp.q.includes('@') ? 'email' : 'username';
  const { data, error, loading, reload } = useApi(`admin:users:${lp.page}:${lp.q}`, () => api.list({ page: lp.page, search: lp.q || undefined, searchField: field, include: 'servers' }));
  return (
    <div>
      <PageHead
        title="Users"
        sub="Accounts that can sign in to the panel."
        actions={
          <>
            <SearchInput value={lp.query} onValue={lp.setQuery} placeholder="Username or email" />
            <Link href="/admin/users/new" class="btn primary">
              <Plus /> New user
            </Link>
          </>
        }
      />
      <ErrorBlock error={error} retry={reload} />
      <Panel flush>
        {loading && !data ? (
          <Loading />
        ) : !data?.items.length ? (
          <Empty title="No users found" icon={<UsersIcon />} />
        ) : (
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>User</th>
                  <th class="hide-sm">Name</th>
                  <th class="num">Servers</th>
                  <th class="shrink">2FA</th>
                  <th class="shrink">Role</th>
                </tr>
              </thead>
              <tbody>
                {data.items.map((u) => (
                  <tr key={u.id}>
                    <td>
                      <div class="row">
                        <Avatar name={u.username} email={u.email} />
                        <div style={{ minWidth: 0 }}>
                          <Link href={`/admin/users/${u.id}`} class="cell-link">
                            {u.username}
                          </Link>
                          <div class="faint xs truncate">{u.email}</div>
                        </div>
                      </div>
                    </td>
                    <td class="hide-sm">{[u.first_name, u.last_name].filter(Boolean).join(' ') || <span class="faint">—</span>}</td>
                    <td class="num">{rel(u, 'servers').length}</td>
                    <td class="shrink">{u['2fa'] ? <Badge kind="ok">On</Badge> : <Badge>Off</Badge>}</td>
                    <td class="shrink">{u.root_admin ? <Badge kind="accent">Admin</Badge> : <span class="faint small">User</span>}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        {data ? <Pager page={data.pagination.current_page} totalPages={data.pagination.total_pages} total={data.pagination.total} onPage={lp.setPage} /> : null}
      </Panel>
    </div>
  );
}

type UserForm = { email: string; username: string; first_name: string; last_name: string; password: string; root_admin: boolean; external_id: string; language: string };

export function UserEdit({ id }: { id?: number }) {
  const [, navigate] = useLocation();
  const { data: u, error, loading, reload, mutate } = useApi(id ? `admin:user:${id}` : null, () => api.get(id!, 'servers'));
  useTitle(id ? (u ? `${u.username} · Users` : 'User') : 'New user');
  const f = useForm<UserForm>({ email: '', username: '', first_name: '', last_name: '', password: '', root_admin: false, external_id: '', language: 'en' });
  const [del, setDel] = useState(false);
  useEffect(() => {
    if (u) f.setValues({ email: u.email, username: u.username, first_name: u.first_name, last_name: u.last_name, password: '', root_admin: u.root_admin, external_id: u.external_id || '', language: u.language || 'en' });
  }, [u?.id, u?.updated_at]);
  const v = f.values;
  const e = f.errors;
  const self = id === me.value?.id;
  const onSubmit = f.submit(async (vals) => {
    const body: Partial<AdminUser> & { password?: string } = {
      email: vals.email.trim(),
      username: vals.username.trim(),
      first_name: vals.first_name.trim(),
      last_name: vals.last_name.trim(),
      root_admin: vals.root_admin,
      external_id: vals.external_id.trim() || null,
      language: vals.language || 'en',
    };
    if (vals.password) body.password = vals.password;
    if (id) {
      const n = await api.update(id, body);
      mutate((p) => ({ ...p!, ...n }));
      f.set('password')('');
      toast('User saved.');
    } else {
      const n = await api.create(body);
      invalidate('admin:users');
      toast('User created.');
      navigate(`/admin/users/${n.id}`);
    }
  });
  if (id && loading && !u) return <Loading />;
  if (id && !u) return <ErrorBlock error={error} retry={reload} />;
  const servers = u ? rel<any>(u, 'servers') : [];
  return (
    <div>
      <PageHead
        back={{ href: '/admin/users', label: 'Users' }}
        title={
          u ? (
            <span class="row">
              <Avatar name={u.username} email={u.email} size={36} />
              <span class="truncate">{u.username}</span>
            </span>
          ) : (
            'New user'
          )
        }
        sub={u ? `${u.email} · joined ${dateTime(u.created_at)}` : undefined}
        actions={
          u && !self ? (
            <Button variant="danger" onClick={() => setDel(true)}>
              <Trash2 /> Delete
            </Button>
          ) : null
        }
      />
      <div class="grid-2" style={{ gridTemplateColumns: id ? 'minmax(0, 3fr) minmax(0, 2fr)' : 'minmax(0, 1fr)' }}>
        <form onSubmit={onSubmit}>
          <Panel
            title="Account"
            footer={
              <Button type="submit" variant="primary" loading={f.busy}>
                {id ? 'Save user' : 'Create user'}
              </Button>
            }
          >
            <div class="stack-sm">
              {f.error && !Object.keys(e).length ? <ErrorBlock error={f.error} /> : null}
              <div class="form-grid">
                <Input label="Email" type="email" value={v.email} onValue={f.set('email')} error={e.email} required />
                <Input label="Username" value={v.username} onValue={f.set('username')} error={e.username} required />
                <Input label="First name" value={v.first_name} onValue={f.set('first_name')} error={e.first_name || e.name_first} required />
                <Input label="Last name" value={v.last_name} onValue={f.set('last_name')} error={e.last_name || e.name_last} required />
                <Input
                  label="Password"
                  type="password"
                  value={v.password}
                  onValue={f.set('password')}
                  error={e.password}
                  autoComplete="new-password"
                  help={id ? 'Leave empty to keep the current password.' : 'Optional. Without one, the user gets an email to set it.'}
                />
                <Input label="External ID" value={v.external_id} onValue={f.set('external_id')} error={e.external_id} mono />
                <Input label="Language" value={v.language} onValue={f.set('language')} error={e.language} />
              </div>
              <Switch checked={v.root_admin} disabled={self} onChange={f.set('root_admin')} label="Administrator: full access to the admin area" />
            </div>
          </Panel>
        </form>
        {id ? (
          <Panel flush title="Servers" sub={`${servers.length} owned`}>
            {!servers.length ? (
              <Empty title="No servers" />
            ) : (
              <table class="table">
                <tbody>
                  {servers.map((s) => (
                    <tr key={s.id}>
                      <td>
                        <Link href={`/admin/servers/${s.id}`} class="cell-link">
                          {s.name}
                        </Link>
                        <div class="faint xs mono">{s.identifier}</div>
                      </td>
                      <td class="num">{mb(s.limits?.memory)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </Panel>
        ) : null}
      </div>
      <ConfirmModal
        open={del}
        onClose={() => setDel(false)}
        title="Delete user"
        confirmLabel="Delete user"
        requireText={u?.username}
        onConfirm={async () => {
          await api.remove(id!);
          invalidate('admin:users');
          navigate('/admin/users');
        }}
      >
        Users that still own servers cannot be deleted.
      </ConfirmModal>
    </div>
  );
}
