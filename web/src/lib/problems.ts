import { signal } from '@preact/signals';
import { assistant as api, Problem } from '@/api/assistant';
import { assistantVisible, ask } from './assistant';

// What went wrong on the person's servers: the nodes watch the consoles, this asks
// the panel for it on every page, and components/assistant/Problems.tsx shows it.
const EVERY = 15_000;
const WEEK = 7 * 86_400_000;

const problems = signal<Problem[]>([]);

// ---------- which ones were dealt with ----------
const KEY = 'rx-problems';
/** Until when (ms) a problem, as it happened before that, isn't shown again. */
type Quiet = Record<string, number>;
function load(): Quiet {
  try {
    return JSON.parse(localStorage.getItem(KEY) || '{}') || {};
  } catch {
    return {};
  }
}
const quiet = signal<Quiet>(load());
// Closing it in one tab closes it in all.
addEventListener('storage', (e) => {
  if (e.key === KEY) quiet.value = load();
});
const key = (p: Problem) => `${p.server}:${p.id}`;
function hush(p: Problem, until: number) {
  const old = Date.now() - WEEK;
  quiet.value = { ...Object.fromEntries(Object.entries(load()).filter(([, t]) => t > old)), [key(p)]: until };
  try {
    localStorage.setItem(KEY, JSON.stringify(quiet.value));
  } catch {
    /* private mode */
  }
}

/** To show now, the newest first. */
export const open = () => problems.value.filter((p) => !(Date.parse(p.at) <= (quiet.value[key(p)] || 0)));

/** Closed without asking: the same error stays quiet for a week, a new crash doesn't. */
export const dismissProblem = (p: Problem) => hush(p, Date.now() + WEEK);

/** Has the assistant look at it. If it comes back after that, it's shown again. */
export async function askAbout(p: Problem) {
  const text = p.kind === 'crash' ? 'This server crashed. Find out why and fix it.' : 'This server has an error in its console. Find out why and fix it.';
  if (await ask({ text, server: p.server, problem: p.id })) hush(p, Date.parse(p.at));
}

/** Asks for them while the page is in view. Returns what ends it. */
export function watchProblems(): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let alive = true;
  const look = async () => {
    clearTimeout(timer);
    if (document.visibilityState === 'visible' && assistantVisible()) {
      // An older panel, or no connection: the next time.
      const found = await api.problems().catch(() => null);
      if (!alive) return;
      if (found) problems.value = found;
    }
    clearTimeout(timer);
    timer = setTimeout(look, EVERY);
  };
  const back = () => void (document.visibilityState === 'visible' && look());
  look();
  document.addEventListener('visibilitychange', back);
  return () => {
    alive = false;
    clearTimeout(timer);
    document.removeEventListener('visibilitychange', back);
    problems.value = [];
  };
}
