import { signal } from '@preact/signals';
import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { useLocation } from 'wouter-preact';
import {
  Search, Server as ServerIcon, LayoutGrid, User as UserIcon, KeyRound, Fingerprint, History, Terminal, Folder, Database, CalendarClock, Users, Archive,
  Network, Rocket, Settings as Cog, HardDrive, MapPin, FolderTree, Egg, Plus, Sun, Moon, LogOut, CornerDownLeft, LayoutDashboard, Blocks,
  Sparkles,
} from 'lucide-preact';
import { serverIndex, loadServerIndex, powerStates } from '@/lib/servers';
import { theme, toggleTheme, user } from '@/lib/store';
import { cls, ipPort } from '@/lib/format';
import { stateKind } from './status';

export const paletteOpen = signal(false);
export const openPalette = () => (paletteOpen.value = true);

interface Item {
  id: string;
  group: string;
  label: string;
  hint?: string;
  icon: any;
  keywords?: string;
  dot?: string;
  run: () => void;
}

// Cheap fuzzy score: prefix > word start > substring > in-order letters. 0 = no match.
function score(q: string, text: string, loose = true): number {
  const t = text.toLowerCase();
  if (!q) return 1;
  if (t.startsWith(q)) return 100 - t.length / 100;
  const wi = t.indexOf(' ' + q);
  if (wi >= 0) return 80 - wi / 100;
  const si = t.indexOf(q);
  if (si >= 0) return 60 - si / 100;
  if (!loose) return 0;
  let i = 0;
  for (const ch of t) if (ch === q[i]) i++;
  return i === q.length ? 20 : 0;
}

export function primaryAddress(s: any): string | undefined {
  const allocs = (s.relationships?.allocations?.data || []).map((d: any) => d.attributes);
  const a = allocs.find((x: any) => x.is_default) || allocs[0];
  return a ? ipPort(a.ip, a.port, a.ip_alias) : undefined;
}

export function CommandPalette({ onSignOut }: { onSignOut: () => void }) {
  const [loc, navigate] = useLocation();
  const open = paletteOpen.value;
  const [q, setQ] = useState('');
  const [active, setActive] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        paletteOpen.value = !paletteOpen.peek();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  useEffect(() => {
    if (!open) return;
    setQ('');
    setActive(0);
    loadServerIndex();
    const prev = document.activeElement as HTMLElement | null;
    requestAnimationFrame(() => input.current?.focus());
    return () => prev?.focus?.();
  }, [open]);

  const close = () => (paletteOpen.value = false);
  const go = (href: string) => () => navigate(href);

  const items = useMemo<Item[]>(() => {
    const out: Item[] = [];
    const states = powerStates.value;
    for (const s of serverIndex.value || []) {
      const addr = primaryAddress(s);
      out.push({
        id: `srv:${s.identifier}`,
        group: 'Servers',
        label: s.name,
        hint: [addr, s.node].filter(Boolean).join(' · '),
        keywords: `${s.identifier} ${s.description || ''} ${addr || ''} ${s.node}`,
        icon: ServerIcon,
        dot: stateKind(states[s.identifier]?.state) || '',
        run: go(`/server/${s.identifier}`),
      });
    }
    const m = loc.match(/^\/server\/([^/]+)/);
    if (m) {
      const base = `/server/${m[1]}`;
      const name = serverIndex.value?.find((s) => s.identifier === m[1])?.name || 'This server';
      const pages: [string, string, any][] = [
        ['Console', '', Terminal], ['Files', '/files', Folder], ['Databases', '/databases', Database], ['Schedules', '/schedules', CalendarClock],
        ['Users', '/users', Users], ['Backups', '/backups', Archive], ['Network', '/network', Network], ['Startup', '/startup', Rocket],
        ['Settings', '/settings', Cog], ['Activity', '/activity', History],
      ];
      for (const [label, path, icon] of pages) out.push({ id: `here:${path}`, group: name, label, icon, keywords: 'server', run: go(base + path) });
    }
    const nav: [string, string, any, string?][] = [
      ['Servers', '/', LayoutGrid, 'dashboard home'], ['Account', '/account', UserIcon, 'profile email password two-factor 2fa'],
      ['API keys', '/account/api', KeyRound, 'account tokens'], ['SSH keys', '/account/ssh', Fingerprint, 'account sftp'],
      ['Account activity', '/account/activity', History, 'log audit'],
    ];
    for (const [label, href, icon, kw] of nav) out.push({ id: `nav:${href}`, group: 'Go to', label, icon, keywords: kw, run: go(href) });
    if (user.value?.admin) {
      const admin: [string, string, any, string?][] = [
        ['Overview', '/admin', LayoutDashboard], ['Panel settings', '/admin/settings', Cog], ['Application API', '/admin/api', KeyRound, 'keys'],
        ['Database hosts', '/admin/databases', Database], ['Locations', '/admin/locations', MapPin], ['Nodes', '/admin/nodes', HardDrive, 'wings daemon'],
        ['All servers', '/admin/servers', ServerIcon], ['Users', '/admin/users', Users], ['Mounts', '/admin/mounts', FolderTree], ['Nests and eggs', '/admin/nests', Egg],
        ['Extensions', '/admin/extensions', Blocks, 'plugins mods modrinth fetch minecraft'], ['Assistant', '/admin/assistant', Sparkles, 'ai claude chatgpt openai agent'], ['Create server', '/admin/servers/new', Plus, 'new add'], ['Create node', '/admin/nodes/new', Plus, 'new add'], ['Create user', '/admin/users/new', Plus, 'new add'],
      ];
      for (const [label, href, icon, kw] of admin) out.push({ id: `adm:${href}`, group: 'Admin', label, icon, keywords: `admin ${kw || ''}`, run: go(href) });
    }
    const dark = theme.value === 'dark';
    out.push({ id: 'act:theme', group: 'Actions', label: dark ? 'Switch to light theme' : 'Switch to dark theme', icon: dark ? Sun : Moon, keywords: 'theme appearance mode', run: toggleTheme });
    out.push({ id: 'act:logout', group: 'Actions', label: 'Sign out', icon: LogOut, keywords: 'logout log out exit', run: onSignOut });
    return out;
  }, [serverIndex.value, powerStates.value, loc, theme.value, user.value]);

  const results = useMemo(() => {
    const query = q.trim().toLowerCase();
    if (!query) {
      // Default view: a few servers, the current server's pages, navigation and actions.
      const seen = new Map<string, number>();
      return items.filter((it) => {
        const n = (seen.get(it.group) || 0) + 1;
        seen.set(it.group, n);
        return it.group === 'Servers' ? n <= 6 : it.group !== 'Admin';
      });
    }
    return items
      .map((it) => ({ it, s: Math.max(score(query, it.label) * 1.2, score(query, `${it.label} ${it.keywords || ''} ${it.hint || ''}`, false)) }))
      .filter((x) => x.s > 0)
      .sort((a, b) => b.s - a.s)
      .slice(0, 40)
      .map((x) => x.it);
  }, [items, q]);

  // Groups stay contiguous, in the order they first appear.
  const grouped = useMemo(() => {
    const map = new Map<string, Item[]>();
    for (const it of results) {
      if (!map.has(it.group)) map.set(it.group, []);
      map.get(it.group)!.push(it);
    }
    return [...map].map(([group, items]) => ({ group, items }));
  }, [results]);
  const flat = grouped.flatMap((g) => g.items);

  useEffect(() => setActive(0), [q]);
  useEffect(() => {
    list.current?.querySelector('[data-active="true"]')?.scrollIntoView({ block: 'nearest' });
  }, [active, open]);

  if (!open) return null;

  const run = (it?: Item) => {
    if (!it) return;
    close();
    it.run();
  };
  const onKey = (e: KeyboardEvent) => {
    const n = flat.length;
    if (e.key === 'ArrowDown') (e.preventDefault(), setActive((a) => (n ? (a + 1) % n : 0)));
    else if (e.key === 'ArrowUp') (e.preventDefault(), setActive((a) => (n ? (a - 1 + n) % n : 0)));
    else if (e.key === 'Enter') (e.preventDefault(), run(flat[active]));
    else if (e.key === 'Escape') (e.preventDefault(), close());
    else if (e.key === 'Tab') e.preventDefault();
  };

  let idx = -1;
  return (
    <div class="palette-backdrop" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div class="palette" role="dialog" aria-modal="true" aria-label="Command palette">
        <div class="palette-input">
          <Search aria-hidden="true" />
          <input
            ref={input}
            value={q}
            onInput={(e) => setQ((e.target as HTMLInputElement).value)}
            onKeyDown={onKey}
            placeholder="Search servers, pages and actions"
            aria-label="Search"
            role="combobox"
            aria-expanded="true"
            aria-controls="palette-list"
            aria-activedescendant={flat[active] ? `pi-${flat[active].id}` : undefined}
            autoComplete="off"
            spellcheck={false}
          />
          <kbd class="kbd">Esc</kbd>
        </div>
        <div class="palette-list" id="palette-list" role="listbox" ref={list}>
          {!flat.length ? (
            <div class="palette-empty">{serverIndex.value === null ? 'Loading…' : `Nothing matches “${q}”.`}</div>
          ) : (
            grouped.map((g) => (
              <div class="palette-group" key={g.group} role="group" aria-label={g.group}>
                <div class="palette-label">{g.group}</div>
                {g.items.map((it) => {
                  idx++;
                  const i = idx;
                  return (
                    <div
                      key={it.id}
                      id={`pi-${it.id}`}
                      role="option"
                      aria-selected={i === active}
                      data-active={i === active}
                      class={cls('palette-item', i === active && 'active')}
                      onMouseMove={() => i !== active && setActive(i)}
                      onClick={() => run(it)}
                    >
                      <span class="palette-icon">
                        <it.icon aria-hidden="true" />
                        {it.dot !== undefined ? <span class={cls('dot', it.dot)} /> : null}
                      </span>
                      <span class="palette-text">
                        <span class="truncate">{it.label}</span>
                        {it.hint ? <span class="palette-hint truncate mono">{it.hint}</span> : null}
                      </span>
                      <CornerDownLeft class="palette-enter" aria-hidden="true" />
                    </div>
                  );
                })}
              </div>
            ))
          )}
        </div>
        <div class="palette-foot">
          <span>
            <kbd class="kbd">↑</kbd>
            <kbd class="kbd">↓</kbd> move
          </span>
          <span>
            <kbd class="kbd">↵</kbd> open
          </span>
          <span class="right">
            <kbd class="kbd">Ctrl</kbd>
            <kbd class="kbd">K</kbd> toggle
          </span>
        </div>
      </div>
    </div>
  );
}
