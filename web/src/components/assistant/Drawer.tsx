import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { useRoute } from 'wouter-preact';
import { ArrowUp, History, Plus, Settings as Cog, Sparkles, Square, Trash2, X } from 'lucide-preact';
import { assistant as api, ChatInfo, Level } from '@/api/assistant';
import { chat, choice, drawer, info, infoError, loadInfo, newChat, openChat, pick, removeChat, send, stop, toggleDrawer } from '@/lib/assistant';
import { currentServer, serverIndex } from '@/lib/servers';
import { ago, cls } from '@/lib/format';
import { toast } from '@/lib/toast';
import { Button, ErrorBlock, Loading, Menu, Select } from '@/components/ui';
import { Accounts } from './Connect';
import { Message } from './Messages';

const LEVELS: Record<Level, string> = { look: 'Look only', ask: 'Ask before changes', edit: 'Make changes, ask if risky', full: 'Full access' };

const IDEAS_SERVER = ["Why isn't the server starting?", 'Is anything wrong in the console?', 'Make a backup and restart', 'Which settings should I change for better performance?'];
const IDEAS = ['How are my servers doing?', 'Which of my servers use the most memory?'];

function ChatsMenu() {
  const [list, setList] = useState<ChatInfo[] | null>(null);
  return (
    <Menu
      panelClass="ai-history"
      trigger={({ toggle, open }) => (
        <Button
          variant="ghost"
          size="sm"
          icon
          aria-label="Earlier chats"
          title="Earlier chats"
          aria-expanded={open}
          onClick={() => {
            if (!open) api.chats().then(setList, toast.error);
            toggle();
          }}
        >
          <History />
        </Button>
      )}
    >
      {(close) => (
        <div class="menu-scroll">
          {!list ? <div class="menu-label">Loading…</div> : !list.length ? <div class="menu-label">No chats yet.</div> : null}
          {list?.map((c) => (
            <div class="ai-history-row" key={c.id}>
              <button
                class={cls(chat.value?.id === c.id && 'current')}
                onClick={() => {
                  close();
                  openChat(c.id).catch(toast.error);
                }}
              >
                <span class="grow" style={{ minWidth: 0 }}>
                  <span class="truncate" style={{ display: 'block' }}>
                    {c.title}
                  </span>
                  <span class="faint xs">{c.running ? 'Working…' : ago(c.updated_at)}</span>
                </span>
              </button>
              <Button
                size="sm"
                variant="ghost"
                icon
                aria-label={`Delete ${c.title}`}
                title="Delete"
                onClick={async () => {
                  try {
                    await removeChat(c.id);
                    setList((l) => l && l.filter((x) => x.id !== c.id));
                  } catch (e) {
                    toast.error(e);
                  }
                }}
              >
                <Trash2 />
              </Button>
            </div>
          ))}
        </div>
      )}
    </Menu>
  );
}

function Composer({ server, onAccounts }: { server: string | null; onAccounts: () => void }) {
  const o = info.value!;
  const c = choice(o)!;
  const conn = o.connections.find((x) => x.id === c.connection)!;
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const box = useRef<HTMLTextAreaElement>(null);
  const running = !!chat.value?.running;

  useEffect(() => {
    const t = setTimeout(() => box.current?.focus(), 60);
    return () => clearTimeout(t);
  }, []);
  useLayoutEffect(() => {
    const b = box.current;
    if (!b) return;
    b.style.height = 'auto';
    b.style.height = `${Math.min(200, b.scrollHeight + 2)}px`;
  }, [text]);

  const go = async (t = text) => {
    if (!t.trim() || busy || running) return;
    setBusy(true);
    try {
      await send({ ...c, text: t, server });
      setText('');
    } catch (e) {
      toast.error(e);
      loadInfo();
    }
    setBusy(false);
  };
  const ideas = server ? IDEAS_SERVER : IDEAS;
  return (
    <>
      {!chat.value ? (
        <div class="ai-ideas">
          {ideas.map((i) => (
            <button type="button" key={i} disabled={busy} onClick={() => go(i)}>
              {i}
            </button>
          ))}
        </div>
      ) : null}
      <form
        class="ai-composer"
        onSubmit={(e) => {
          e.preventDefault();
          go();
        }}
      >
        <div class="ai-box">
          <textarea
            ref={box}
            rows={1}
            value={text}
            placeholder={chat.value ? 'Reply' : server ? 'Ask about this server' : 'Ask about your servers'}
            aria-label="Message to the assistant"
            onInput={(e) => setText((e.target as HTMLTextAreaElement).value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
                e.preventDefault();
                go();
              }
            }}
          />
          {running ? (
            <Button icon aria-label="Stop" title="Stop" onClick={() => stop().catch(toast.error)}>
              <Square />
            </Button>
          ) : (
            <Button type="submit" variant="primary" icon aria-label="Send" title="Send" loading={busy} disabled={!text.trim()}>
              {busy ? null : <ArrowUp />}
            </Button>
          )}
        </div>
        <div class="ai-picks">
          <Select
            size="sm"
            aria-label="Model"
            value={`${c.connection}\n${c.model}`}
            onValue={(v) => {
              const [connection, model] = v.split('\n');
              pick({ connection, model });
            }}
            options={o.connections.map((x) => ({ group: x.name, options: x.models.map((m) => ({ value: `${x.id}\n${m.id}`, label: m.name })) }))}
          />
          <Select size="sm" aria-label="What it may do" class={c.level === 'full' ? 'ai-full' : undefined} value={c.level} onValue={(v) => pick({ level: v as Level })} options={o.levels.map((l) => ({ value: l, label: LEVELS[l] }))} />
        </div>
        {c.level === 'full' ? <p class="ai-hint warn">Full access: it does everything without asking, deleting included.</p> : null}
        {conn.provider === 'chatgpt' ? (
          <p class="ai-hint">
            Using ChatGPT plan ·{' '}
            <a href="https://chatgpt.com/settings/usage" target="_blank" rel="noreferrer">
              Manage usage
            </a>
          </p>
        ) : (
          <p class="ai-hint">
            It can be wrong. Check what matters. <button type="button" onClick={onAccounts}>AI accounts</button>
          </p>
        )}
      </form>
    </>
  );
}

export default function Drawer() {
  const o = info.value;
  const c = chat.value;
  const [accounts, setAccounts] = useState(false);
  const [match, params] = useRoute('/server/:id/*?');
  const server = match ? (params as any).id.slice(0, 8) : null;
  const name = currentServer.value?.id === server ? currentServer.value?.name : serverIndex.value?.find((s) => s.identifier === server)?.name;
  const body = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const open = drawer.value;
  const setup = !!o && (accounts || !o.connections.length);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !document.querySelector('.modal-backdrop, .select-list, .ai-history')) toggleDrawer(false);
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [open]);

  // A chat that was just opened or started is what to look at.
  useEffect(() => {
    if (c) setAccounts(false);
  }, [c?.id]);

  // Follow the answer, unless the person scrolled up to read.
  useLayoutEffect(() => {
    const b = body.current;
    if (b && (setup || stick.current)) b.scrollTop = setup ? 0 : b.scrollHeight;
  }, [c, open, setup]);
  useLayoutEffect(() => {
    stick.current = true;
  }, [c?.id, c?.turns.length]);

  if (!open) return null;
  return (
    <aside class="ai-drawer" aria-label="Assistant">
      <header class="ai-head">
        <Sparkles aria-hidden="true" />
        <div class="grow truncate">
          <strong>{c && !setup ? c.title : 'Assistant'}</strong>
        </div>
        {o?.connections.length ? (
          <>
            <Button variant="ghost" size="sm" icon aria-label="New chat" title="New chat" onClick={() => (newChat(), setAccounts(false))}>
              <Plus />
            </Button>
            <ChatsMenu />
            <Button variant="ghost" size="sm" icon aria-label="AI accounts" title="AI accounts" class={accounts ? 'pressed' : undefined} onClick={() => setAccounts(!accounts)}>
              <Cog />
            </Button>
          </>
        ) : null}
        <Button variant="ghost" size="sm" icon aria-label="Close" title="Close" onClick={() => toggleDrawer(false)}>
          <X />
        </Button>
      </header>
      <div
        class="ai-body"
        ref={body}
        onScroll={(e) => {
          const b = e.currentTarget as HTMLDivElement;
          stick.current = b.scrollHeight - b.scrollTop - b.clientHeight < 60;
        }}
      >
        {!o ? (
          infoError.value ? <ErrorBlock error={infoError.value} retry={loadInfo} /> : <Loading />
        ) : setup ? (
          <Accounts o={o} onBack={o.connections.length ? () => setAccounts(false) : undefined} />
        ) : c ? (
          <div class="ai-messages" aria-live="polite" aria-busy={c.running}>
            {c.turns.map((t, i) => (
              <Message key={i} turn={t} live={c.running && i === c.turns.length - 1} here={server} />
            ))}
            {c.running && c.turns[c.turns.length - 1]?.role === 'user' ? <div class="ai-thinking">Thinking…</div> : null}
          </div>
        ) : (
          <div class="ai-empty">
            <Sparkles aria-hidden="true" />
            <h3>{server ? `What should I do on ${name || 'this server'}?` : 'What can I do for you?'}</h3>
            <p class="muted small">I can read the console and files, find out what's wrong and fix it.</p>
          </div>
        )}
      </div>
      {o && !setup ? <Composer server={server} onAccounts={() => setAccounts(true)} /> : null}
    </aside>
  );
}
