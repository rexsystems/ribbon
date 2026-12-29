import { useState } from 'preact/hooks';
import { ChevronLeft, ExternalLink, Plus, Trash2 } from 'lucide-preact';
import { assistant as api, Connection, Model, Overview, Provider } from '@/api/assistant';
import { loadInfo, pick } from '@/lib/assistant';
import { user } from '@/lib/store';
import { Alert, Badge, Button, Checkbox, CodeBox, ConfirmModal, ErrorBlock, Input, Modal, SearchInput, Select } from '@/components/ui';

const KEYS: Record<Exclude<Provider, 'chatgpt' | 'custom'>, { name: string; url: string }> = {
  anthropic: { name: 'Claude (Anthropic)', url: 'https://platform.claude.com/settings/keys' },
  openai: { name: 'OpenAI', url: 'https://platform.openai.com/api-keys' },
  gemini: { name: 'Google Gemini', url: 'https://aistudio.google.com/apikey' },
  openrouter: { name: 'OpenRouter', url: 'https://openrouter.ai/keys' },
  mistral: { name: 'Mistral', url: 'https://console.mistral.ai/api-keys' },
  deepseek: { name: 'DeepSeek', url: 'https://platform.deepseek.com/api_keys' },
  groq: { name: 'Groq', url: 'https://console.groq.com/keys' },
  xai: { name: 'xAI', url: 'https://console.x.ai' },
};
/** Good ones to start with, when the account has them. */
const FIRST = ['claude-opus-5-6', 'claude-sonnet-5-6', 'claude-haiku-5-5'];

function suggest(models: Model[]): Model[] {
  const known = FIRST.flatMap((id) => models.filter((m) => m.id === id));
  return known.length ? known : models.slice(0, models.length > 12 ? 1 : 6);
}

function ModelPicker({ all, value, onValue }: { all: Model[]; value: Model[]; onValue: (m: Model[]) => void }) {
  const [q, setQ] = useState('');
  const has = (m: Model) => value.some((x) => x.id === m.id);
  const list = all.filter((m) => !q || `${m.name} ${m.id}`.toLowerCase().includes(q.toLowerCase()));
  return (
    <div class="field">
      <span class="label">Models to use ({value.length})</span>
      {all.length > 8 ? <SearchInput value={q} onValue={setQ} placeholder="Find a model" /> : null}
      <div class="ai-models">
        {list.slice(0, 200).map((m) => (
          <Checkbox key={m.id} checked={has(m)} onChange={(on) => onValue(on ? [...value, m] : value.filter((x) => x.id !== m.id))} label={m.name} desc={m.name !== m.id ? <span class="mono">{m.id}</span> : undefined} />
        ))}
        {!list.length ? <p class="faint small">No model matches.</p> : null}
      </div>
    </div>
  );
}

function ChatGptSteps({ onDone }: { onDone: (c: Connection) => void }) {
  const [url, setUrl] = useState('');
  const [address, setAddress] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const run = async (fn: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(e);
    }
    setBusy(false);
  };
  return (
    <div class="ai-card">
      <h4>Use your ChatGPT plan</h4>
      <p class="muted small">Go, Plus, Pro and Business plans work here without paying for an API. Only you can use it.</p>
      {error ? <ErrorBlock error={error} /> : null}
      {!url ? (
        <Button
          variant="primary"
          loading={busy}
          onClick={() =>
            run(async () => {
              // Opened first: a browser blocks windows that come later than the click.
              const w = window.open('', '_blank');
              try {
                const u = await api.chatgptBegin();
                setUrl(u);
                if (w) {
                  w.opener = null;
                  w.location.href = u;
                }
              } catch (e) {
                w?.close();
                throw e;
              }
            })
          }
        >
          Continue with ChatGPT
        </Button>
      ) : (
        <form
          class="stack-sm"
          onSubmit={(e) => {
            e.preventDefault();
            run(async () => onDone(await api.chatgptFinish(address)));
          }}
        >
          <ol class="ai-steps">
            <li>
              Sign in and allow it in the tab that opened.{' '}
              <a href={url} target="_blank" rel="noreferrer">
                Open it again
              </a>
            </li>
            <li>
              You end up on a page that doesn't load, at <span class="mono">127.0.0.1</span>. That's expected.
            </li>
            <li>Copy that page's whole address and paste it here.</li>
          </ol>
          <Input label="Address" value={address} onValue={setAddress} placeholder="http://127.0.0.1:1455/auth/callback?code=…" mono autoComplete="off" required />
          <div class="row">
            <Button type="submit" variant="primary" loading={busy} disabled={!address.trim()}>
              Finish
            </Button>
            <Button onClick={() => setUrl('')}>Cancel</Button>
          </div>
        </form>
      )}
    </div>
  );
}

function KeyForm({ o, onDone }: { o: Overview; onDone: (c: Connection) => void }) {
  const [provider, setProvider] = useState<Provider>('anthropic');
  const [key, setKey] = useState('');
  const [url, setUrl] = useState('');
  const [shared, setShared] = useState(false);
  const [all, setAll] = useState<Model[] | null>(null);
  const [models, setModels] = useState<Model[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const custom = provider === 'custom';
  const again = () => (setAll(null), setError(null));

  const submit = async (e: Event) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    const body = { provider, key: key.trim(), url: url.trim() || undefined };
    try {
      if (!all) {
        const list = await api.check(body);
        setAll(list);
        setModels(suggest(list));
      } else onDone(await api.connect({ ...body, shared, models }));
    } catch (err) {
      setError(err);
    }
    setBusy(false);
  };
  return (
    <form class="ai-card stack-sm" onSubmit={submit}>
      <h4>Use an API key</h4>
      {error ? <ErrorBlock error={error} /> : null}
      <Select
        label="Service"
        value={provider}
        onValue={(v) => (setProvider(v as Provider), setUrl(''), again())}
        options={[...Object.entries(KEYS).map(([value, k]) => ({ value, label: k.name })), ...(o.can_share ? [{ value: 'custom', label: 'Your own (Ollama, LM Studio, a gateway)' }] : [])]}
      />
      {custom ? <Input label="Address" value={url} onValue={(v) => (setUrl(v), again())} placeholder="http://127.0.0.1:11434/v1" mono required help="Any server that speaks the OpenAI chat format. The panel connects to it, not your browser." /> : null}
      <Input
        label="API key"
        type="password"
        value={key}
        onValue={(v) => (setKey(v), again())}
        required={!custom}
        autoComplete="off"
        help={
          custom ? (
            'Leave empty if it has none.'
          ) : (
            <a href={KEYS[provider as keyof typeof KEYS].url} target="_blank" rel="noreferrer">
              Get a key <ExternalLink class="inline-icon" />
            </a>
          )
        }
      />
      {all ? <ModelPicker all={all} value={models} onValue={setModels} /> : null}
      {all && o.can_share ? <Checkbox checked={shared} onChange={setShared} label="Share with everyone who can use the assistant" desc="They use it, you pay for it. They never see the key." /> : null}
      <div>
        <Button type="submit" variant="primary" loading={busy} disabled={all ? !models.length : custom ? !url.trim() : !key.trim()}>
          {all ? 'Connect' : 'Check the key'}
        </Button>
      </div>
    </form>
  );
}

function OtherApps({ o }: { o: Overview }) {
  if (!o.mcp && !user.value?.admin) return null;
  return (
    <div class="ai-card stack-sm">
      <h4>Have a Claude Pro or Max plan?</h4>
      <p class="muted small">Anthropic only lets a plan be used in its own apps, not in this chat. But Claude Code, on your plan, can use this panel with the same tools. So can Codex, Cursor and others.</p>
      {o.mcp ? (
        <>
          <p class="muted small">
            Make a key in <a href="/account/api">Account &gt; API keys</a>, then run:
          </p>
          <CodeBox text={`claude mcp add --transport http ribbon ${o.mcp} --header "Authorization: Bearer YOUR_KEY"`} />
          <p class="faint xs">That app can do what you can do on your servers, so keep its questions before changes on.</p>
        </>
      ) : (
        <p class="muted small">
          It's off on this panel. Turn on "Other AI apps" in <a href="/admin/assistant">Admin &gt; Assistant</a>.
        </p>
      )}
    </div>
  );
}

function EditModels({ c, onClose }: { c: Connection; onClose: () => void }) {
  const [all, setAll] = useState<Model[] | null>(null);
  const [models, setModels] = useState(c.models);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  if (!all && !busy && !error) {
    setBusy(true);
    api
      .models(c.id)
      .then(setAll, setError)
      .finally(() => setBusy(false));
  }
  return (
    <Modal
      open
      onClose={onClose}
      title={c.name}
      footer={
        <Button
          variant="primary"
          loading={busy}
          disabled={!all || !models.length}
          onClick={async () => {
            setBusy(true);
            try {
              await api.update(c.id, { models });
              await loadInfo();
              onClose();
            } catch (e) {
              setError(e);
            }
            setBusy(false);
          }}
        >
          Save
        </Button>
      }
    >
      {error ? <ErrorBlock error={error} /> : null}
      {all ? <ModelPicker all={all} value={models} onValue={setModels} /> : busy ? <p class="muted">Loading models…</p> : null}
    </Modal>
  );
}

export function Accounts({ o, onBack }: { o: Overview; onBack?: () => void }) {
  const [adding, setAdding] = useState(!o.connections.length);
  const [gone, setGone] = useState<Connection | null>(null);
  const [edit, setEdit] = useState<Connection | null>(null);
  const [plan, setPlan] = useState(false);
  const done = async (c: Connection) => {
    pick({ connection: c.id, model: c.models[0].id });
    await loadInfo();
    setAdding(false);
    if (c.provider === 'chatgpt') setPlan(true);
    else onBack?.();
  };
  return (
    <div class="ai-accounts stack">
      {onBack ? (
        <button type="button" class="back-link ai-back" onClick={onBack}>
          <ChevronLeft /> Back to the chat
        </button>
      ) : null}
      {o.connections.length ? (
        <div class="stack-sm">
          <h3>AI accounts</h3>
          {o.connections.map((c) => (
            <div class="ai-account" key={c.id}>
              <div class="grow" style={{ minWidth: 0 }}>
                <div class="truncate">
                  <strong>{c.name}</strong> {c.shared ? <Badge>shared</Badge> : null}
                </div>
                <div class="faint xs truncate">{c.models.map((m) => m.name).join(', ')}</div>
              </div>
              {c.own || (c.shared && o.can_share) ? (
                <>
                  <Button size="sm" variant="ghost" onClick={() => setEdit(c)}>
                    Models
                  </Button>
                  <Button size="sm" variant="ghost" icon aria-label={`Remove ${c.name}`} title="Remove" onClick={() => setGone(c)}>
                    <Trash2 />
                  </Button>
                </>
              ) : null}
            </div>
          ))}
        </div>
      ) : (
        <div>
          <h3>Connect an AI account</h3>
          <p class="muted small mt-sm">{o.can_connect ? 'The assistant works with your own account at an AI service.' : 'No AI account is set up yet. An admin has to add one.'}</p>
        </div>
      )}
      {o.can_connect && !adding ? (
        <div>
          <Button onClick={() => setAdding(true)}>
            <Plus /> Add an account
          </Button>
        </div>
      ) : null}
      {o.can_connect && adding ? (
        <>
          {o.chatgpt ? <ChatGptSteps onDone={done} /> : null}
          <KeyForm o={o} onDone={done} />
        </>
      ) : null}
      <OtherApps o={o} />
      <p class="faint xs">What the assistant reads while it works, like console lines and config files, is sent to the service you pick.</p>

      {edit ? <EditModels c={edit} onClose={() => setEdit(null)} /> : null}
      <ConfirmModal
        open={!!gone}
        onClose={() => setGone(null)}
        title={`Remove ${gone?.name}?`}
        confirmLabel="Remove"
        onConfirm={async () => {
          await api.disconnect(gone!.id);
          await loadInfo();
        }}
      >
        {gone?.shared ? 'Nobody on this panel will be able to use it anymore.' : 'Your chats stay, but need another account to go on.'}
      </ConfirmModal>
      <Modal
        open={plan}
        onClose={() => (setPlan(false), onBack?.())}
        title="You're using your ChatGPT plan"
        footer={
          <Button variant="primary" onClick={() => (setPlan(false), onBack?.())}>
            Got it
          </Button>
        }
      >
        <Alert>
          What you ask the assistant here counts towards your ChatGPT plan. You can see and limit it in{' '}
          <a href="https://chatgpt.com/settings/usage" target="_blank" rel="noreferrer">
            ChatGPT's settings
          </a>
          .
        </Alert>
      </Modal>
    </div>
  );
}
