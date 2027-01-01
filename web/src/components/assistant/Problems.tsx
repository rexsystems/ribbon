import { useEffect, useState } from 'preact/hooks';
import { useLocation } from 'wouter-preact';
import { CircleAlert, Sparkles, X } from 'lucide-preact';
import { Problem } from '@/api/assistant';
import { askAbout, dismissProblem, open, watchProblems } from '@/lib/problems';
import { ago, cls } from '@/lib/format';
import { toast } from '@/lib/toast';
import { Button } from '@/components/ui';

const MOST = 3;

function Card({ p }: { p: Problem }) {
  const [busy, setBusy] = useState(false);
  const [, navigate] = useLocation();
  const fix = async () => {
    setBusy(true);
    try {
      await askAbout(p);
    } catch (e) {
      toast.error(e);
    }
    setBusy(false);
  };
  return (
    <div class={cls('toast problem', p.kind)} role="alert">
      <span class="toast-icon" aria-hidden="true">
        <CircleAlert />
      </span>
      <div class="grow">
        <div class="problem-name">
          <strong class="truncate">{p.kind === 'crash' ? `${p.name} crashed` : `Error on ${p.name}`}</strong>
          <span class="faint xs nowrap">{ago(p.at)}</span>
        </div>
        <div class="problem-text mono" title={p.title}>
          {p.title}
        </div>
        {p.more ? <div class="faint xs">{p.more === 1 ? 'and 1 more error' : `and ${p.more} more errors`}</div> : null}
        <div class="problem-actions">
          <Button size="sm" variant="primary" loading={busy} onClick={fix}>
            {busy ? null : <Sparkles />} Fix with AI
          </Button>
          <Button size="sm" variant="ghost" onClick={() => navigate(`/server/${p.server}`)}>
            Open console
          </Button>
        </div>
      </div>
      <button class="btn ghost sm icon" aria-label="Dismiss" title="Dismiss" onClick={() => dismissProblem(p)}>
        <X />
      </button>
    </div>
  );
}

/** Servers that crashed or printed an error, each with a button that has the assistant look at it. */
export function Problems() {
  useEffect(watchProblems, []);
  return (
    <>
      {open()
        .slice(0, MOST)
        .map((p) => (
          <Card p={p} key={`${p.server}:${p.id}:${p.at}`} />
        ))}
    </>
  );
}
