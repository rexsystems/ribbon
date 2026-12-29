import { useEffect, useRef, useState } from 'preact/hooks';
import { useLocation, useSearch } from 'wouter-preact';
import { users as usersApi, AdminUser } from '@/api/admin';
import { useDebounced, useClickOutside } from '@/lib/hooks';
import { Field } from '@/components/ui';
import { cls } from '@/lib/format';

/** page + search state kept in the URL so back/forward works. */
export function useListParams() {
  const [loc, navigate] = useLocation();
  const params = new URLSearchParams(useSearch());
  const page = Math.max(1, Number(params.get('page')) || 1);
  const [query, setQuery] = useState(params.get('q') || '');
  const q = useDebounced(query.trim(), 300);
  const first = useRef(true);
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    navigate(`${loc}${q ? `?q=${encodeURIComponent(q)}` : ''}`, { replace: true });
  }, [q]);
  const setPage = (p: number) => navigate(`${loc}?page=${p}${q ? `&q=${encodeURIComponent(q)}` : ''}`);
  return { page, q, query, setQuery, setPage };
}

export function YesNo({ v }: { v: boolean }) {
  return <span class={v ? 'ok' : 'faint'}>{v ? 'Yes' : 'No'}</span>;
}

/** Searchable user picker backed by the Application API. */
export function UserPicker({ value, onChange, label = 'Owner', error, initial }: { value: number | null; onChange: (u: AdminUser | null) => void; label?: string; error?: string; initial?: AdminUser | null }) {
  const [query, setQuery] = useState('');
  const [open, setOpen] = useState(false);
  const [results, setResults] = useState<AdminUser[]>([]);
  const [picked, setPicked] = useState<AdminUser | null>(initial ?? null);
  const [active, setActive] = useState(0);
  const q = useDebounced(query.trim(), 250);
  const ref = useRef<HTMLDivElement>(null);
  useClickOutside(ref, () => setOpen(false), open);

  useEffect(() => {
    if (initial) setPicked(initial);
  }, [initial?.id]);

  useEffect(() => {
    if (!open) return;
    let alive = true;
    const field = q.includes('@') ? 'email' : 'username';
    usersApi
      .list({ search: q || undefined, searchField: field, per_page: 8 })
      .then((r) => alive && (setResults(r.items), setActive(0)))
      .catch(() => alive && setResults([]));
    return () => {
      alive = false;
    };
  }, [q, open]);

  const choose = (u: AdminUser) => {
    setPicked(u);
    onChange(u);
    setOpen(false);
    setQuery('');
  };

  return (
    <Field label={label} error={error}>
      {(id) => (
        <div class="combo" ref={ref}>
          <input
            id={id}
            class={cls('input', error && 'invalid')}
            role="combobox"
            aria-expanded={open}
            aria-autocomplete="list"
            autoComplete="off"
            placeholder={picked ? `${picked.username} (${picked.email})` : 'Search by username or email'}
            value={query}
            onFocus={() => setOpen(true)}
            onInput={(e) => {
              setQuery((e.target as HTMLInputElement).value);
              setOpen(true);
            }}
            onKeyDown={(e) => {
              if (e.key === 'ArrowDown') {
                e.preventDefault();
                setActive((a) => Math.min(results.length - 1, a + 1));
              } else if (e.key === 'ArrowUp') {
                e.preventDefault();
                setActive((a) => Math.max(0, a - 1));
              } else if (e.key === 'Enter' && open && results[active]) {
                e.preventDefault();
                choose(results[active]);
              }
            }}
          />
          {picked && !query ? <div class="combo-picked">{`${picked.username} · ${picked.email}`}</div> : null}
          {open ? (
            <div class="combo-list menu left" role="listbox">
              {results.length ? (
                results.map((u, i) => (
                  <button type="button" role="option" aria-selected={i === active} class={cls(i === active && 'active', value === u.id && 'selected')} key={u.id} onMouseDown={(e) => e.preventDefault()} onClick={() => choose(u)}>
                    <span class="avatar" style={{ width: 22, height: 22, fontSize: 10 }}>
                      {u.username.slice(0, 2)}
                    </span>
                    <span class="grow truncate">
                      {u.username} <span class="faint">{u.email}</span>
                    </span>
                    {u.root_admin ? <span class="badge accent">Admin</span> : null}
                  </button>
                ))
              ) : (
                <div class="menu-label">No users found</div>
              )}
            </div>
          ) : null}
        </div>
      )}
    </Field>
  );
}

/** A number field that may be left empty: '' becomes null. */
export function optNum(v: string | number | null | undefined): number | null {
  if (v === null || v === undefined || (typeof v === 'string' && v.trim() === '')) return null;
  const n = Number(v);
  return isFinite(n) ? n : null;
}

export function num(v: string | number | null | undefined, fallback = 0): number {
  // Number('') is 0, which would turn an empty optional field into a real value.
  if (v === null || v === undefined || (typeof v === 'string' && v.trim() === '')) return fallback;
  const n = Number(v);
  return isFinite(n) ? n : fallback;
}
