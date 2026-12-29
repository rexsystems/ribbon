import { useState } from 'preact/hooks';
import { Check, ChevronRight, CircleAlert, X } from 'lucide-preact';
import { ToolCall, Turn } from '@/api/assistant';
import { decide } from '@/lib/assistant';
import { serverIndex } from '@/lib/servers';
import { cls } from '@/lib/format';
import { toast } from '@/lib/toast';
import { Button } from '@/components/ui';
import { Markdown } from '@/pages/server/ext/Markdown';

/** What a call would change, shown the way a person would check it. */
function Detail({ t }: { t: ToolCall }) {
  const i = t.input;
  if (t.name === 'edit_file' && typeof i.old_text === 'string')
    return (
      <pre class="code ai-diff">
        {i.old_text.split('\n').map((l: string) => (
          <del>{l || ' '}</del>
        ))}
        {String(i.new_text).split('\n').map((l) => (
          <ins>{l || ' '}</ins>
        ))}
      </pre>
    );
  if (t.name === 'write_file') return <pre class="code">{i.content}</pre>;
  if (t.name === 'send_command') return <pre class="code">{i.command}</pre>;
  if (t.name === 'delete_files') return <pre class="code">{(i.paths || []).join('\n')}</pre>;
  if (t.name === 'panel_api') {
    const rest = { ...(i.query ? { query: i.query } : {}), ...(i.body ? { body: i.body } : {}) };
    return <pre class="code">{`${i.method} ${i.path}${Object.keys(rest).length ? `\n${JSON.stringify(rest, null, 2)}` : ''}`}</pre>;
  }
  const { server: _, ...rest } = i;
  return Object.keys(rest).length ? <pre class="code">{JSON.stringify(rest, null, 2)}</pre> : null;
}

function Tool({ t, here }: { t: ToolCall; here: string | null }) {
  const asking = t.status === 'asking';
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState<'' | 'yes' | 'no'>('');
  const answer = async (allow: boolean) => {
    setBusy(allow ? 'yes' : 'no');
    try {
      await decide(t.id, allow);
    } catch (e) {
      toast.error(e);
    }
    setBusy('');
  };
  const name = t.server && t.server !== here ? serverIndex.value?.find((s) => s.identifier === t.server)?.name || t.server : null;
  const busyNow = t.status === 'running' || t.status === 'queued';
  return (
    <div class={cls('ai-tool', t.status, asking && t.risk === 'danger' && 'danger')}>
      <button type="button" class="ai-tool-head" aria-expanded={open || asking} disabled={asking} onClick={() => setOpen(!open)}>
        <span class="ai-tool-icon" aria-hidden="true">
          {busyNow ? <span class="spin" /> : t.status === 'done' ? <Check /> : t.status === 'denied' ? <X /> : <CircleAlert />}
        </span>
        <span class="grow truncate">
          {t.title || t.name}
          {name ? <span class="faint"> · {name}</span> : null}
        </span>
        <span class="sr-only">{t.status}</span>
        {asking ? null : <ChevronRight class={cls('ai-chevron', open && 'open')} aria-hidden="true" />}
      </button>
      {asking || open ? (
        <div class="ai-tool-body">
          <Detail t={t} />
          {t.output ? <pre class="code ai-output">{t.output}</pre> : null}
        </div>
      ) : null}
      {asking ? (
        <div class="ai-tool-ask">
          <Button size="sm" variant={t.risk === 'danger' ? 'danger' : 'primary'} solid={t.risk === 'danger'} loading={busy === 'yes'} disabled={!!busy} onClick={() => answer(true)}>
            Allow
          </Button>
          <Button size="sm" loading={busy === 'no'} disabled={!!busy} onClick={() => answer(false)}>
            Don't
          </Button>
          {t.risk === 'danger' ? <span class="faint xs">This can't be undone here.</span> : null}
        </div>
      ) : null}
    </div>
  );
}

function Thought({ text, live }: { text: string; live: boolean }) {
  const [open, setOpen] = useState(false);
  if (!text.trim()) return live ? <div class="ai-thinking">Thinking…</div> : null;
  return (
    <div class="ai-thought">
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}>
        {live ? 'Thinking…' : 'Thought about it'} <ChevronRight class={cls('ai-chevron', open && 'open')} aria-hidden="true" />
      </button>
      {open ? <Markdown text={text} html={false} /> : null}
    </div>
  );
}

export function Message({ turn, live, here }: { turn: Turn; live: boolean; here: string | null }) {
  if (turn.role === 'user') return <div class="ai-user">{turn.text}</div>;
  const quiet = live && !turn.text && !turn.tools.length;
  return (
    <div class="ai-reply">
      <Thought text={turn.thought} live={quiet} />
      {turn.text ? <Markdown text={turn.text} html={false} /> : null}
      {turn.tools.length ? (
        <div class="ai-tools">
          {turn.tools.map((t) => (
            <Tool t={t} here={here} key={t.id} />
          ))}
        </div>
      ) : null}
      {turn.error ? (
        <div class="ai-error" role="alert">
          <CircleAlert aria-hidden="true" /> <span>{turn.error}</span>
        </div>
      ) : null}
    </div>
  );
}
