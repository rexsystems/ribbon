import { ribbon } from '/ribbon.js';

const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];
document.documentElement.classList.add('js');

// ---------- the ribbon ----------
/** 0 before `a`, 1 after `b`, smooth between: where the cloth turns over. */
const over = (s, a, b) => {
  const x = Math.min(1, Math.max(0, (s - a) / (b - a)));
  return x * x * (3 - 2 * x);
};

const hero = ribbon($('#ribbon'), {
  width: 0.27,
  fly: 2.7,
  path: (a) =>
    a < 0.8
      ? [[-1.5, -0.3, -0.4], [-0.7, -0.56, -0.2], [0.2, -0.44, 0.1], [0.8, -0.5, 0.15], [0.55, -0.68, -0.15], [-0.1, -0.7, -0.25], [-0.55, -0.82, 0.05], [0, -0.9, 0.3], [0.7, -0.84, 0.25]]
      : [[-1.35, -0.5, -0.45], [-0.75, -0.66, -0.3], [-0.02, -0.42, -0.05], [0.42, 0.12, 0.25], [0.69, 0.57, 0.1], [0.9, 0.44, -0.3], [0.8, 0.12, -0.42], [0.48, -0.05, -0.3], [0.2, -0.22, 0.05], [0.17, -0.5, 0.35], [0.45, -0.66, 0.4], [0.72, -0.5, 0.25], [0.88, -0.22, 0.1]].map(([x, y, z]) => [a < 1.5 ? x + (1.5 - a) * 0.45 : x, y, z]),
  turn: (s) => 1.25 + 0.42 * Math.sin(s * 13 + 0.6) + 3.0 * over(s, 0.47, 0.6) + 3.1 * over(s, 0.64, 0.8),
  scroll: () => Math.min(1, scrollY / innerHeight) * 0.6,
});
if (hero) $('#again').addEventListener('click', () => hero.cast());
else $('#again').remove();

ribbon($('#ribbon-end'), {
  width: 0.24,
  fly: 2.4,
  when: 0.35,
  path: (a) =>
    a < 0.8
      ? [[1.5, -0.1, -0.3], [0.6, -0.42, 0], [-0.3, -0.4, 0.2], [-0.7, -0.62, 0], [-0.1, -0.78, -0.3], [0.6, -0.7, 0.1], [0.8, -0.88, 0.2]]
      : [[1.4, 0.3, -0.5], [0.8, -0.1, -0.2], [0.3, -0.52, 0.1], [-0.12, -0.6, 0.3], [-0.24, -0.28, 0.1], [0, -0.16, -0.3], [0.08, -0.5, -0.3], [-0.35, -0.74, 0.1], [-0.88, -0.62, 0.2]],
  turn: (s) => 1.2 + 1.2 * Math.sin(s * 6.6 + 0.9),
});

// ---------- draw when seen ----------
const seen = new IntersectionObserver(
  (list) => list.forEach((e) => e.isIntersecting && (e.target.classList.add('drawn'), seen.unobserve(e.target))),
  { threshold: 0.35 }
);
$$('[data-draw]').forEach((el) => seen.observe(el));

// The bands are one list twice, so the loop has no seam.
$$('.band-run').forEach((r) => (r.innerHTML += r.innerHTML));

// ---------- copy ----------
async function copy(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const t = document.createElement('textarea');
    t.value = text;
    t.style.cssText = 'position:fixed;opacity:0';
    document.body.append(t);
    t.select();
    const ok = document.execCommand('copy');
    t.remove();
    return ok;
  }
}
$$('.copy').forEach((b) => {
  const label = $('.copy-label', b);
  const was = label.textContent;
  let timer;
  b.addEventListener('click', async () => {
    label.textContent = (await copy(b.dataset.copy)) ? 'Copied' : 'Select it';
    clearTimeout(timer);
    timer = setTimeout(() => (label.textContent = was), 1800);
  });
});

// ---------- the install command ----------
const form = $('#builder');
const SCRIPT = 'https://github.com/rexsystems/ribbon/releases/latest/download/install.sh';
// What someone types ends up in a shell, so only harmless characters get there.
const clean = (v) =>
  v
    .trim()
    .replace(/^https?:\/\//i, '')
    .replace(/[^A-Za-z0-9.@:_+-].*$/, '');

function build() {
  const v = Object.fromEntries(new FormData(form));
  const panel = v.what !== 'node';
  const node = v.what !== 'panel';
  const need = new Set();
  const flags = [];
  const val = (field, flag) => {
    need.add(field);
    const input = form.elements[field];
    flags.push([flag, clean(input.value) || input.placeholder, !clean(input.value)]);
  };
  if (panel) flags.push(['--panel']);
  if (node) flags.push(['--node']);
  if (node && v.db === 'yes') flags.push(['--database-host']);
  let hint;
  if (!panel) {
    need.add('domain');
    const host = clean(form.elements.domain.value);
    flags.push(['--panel-url', `https://${host || form.elements.domain.placeholder}`, !host]);
    val('nodeId', '--node-id');
    val('token', '--token');
    if (v.db === 'yes') val('panelIp', '--panel-ip');
    hint = "Create the node in the panel first. Its Configuration tab has the number and the token.";
  } else if (v.way === 'lan') {
    flags.push(['--lan']);
    hint = "The panel opens at this machine's address on your network, port 8100. It prints the admin password at the end.";
  } else {
    val('domain', '--domain');
    if (v.way === 'cloudflare') {
      if (node) val('nodeDomain', '--node-domain');
      flags.push(['--cloudflare', 'dashboard']);
      hint = 'It tells you what to click in Cloudflare and waits for the tunnel\'s token. Game ports still have to be open.';
    } else {
      val('email', '--email');
      hint = 'Point the address at this machine first and open ports 80 and 443. It prints the admin password at the end.';
    }
  }
  $$('[data-for]', form).forEach((f) => (f.hidden = !(f.dataset.for === 'panel' ? panel : node)));
  $$('[data-field]', form).forEach((f) => (f.hidden = !need.has(f.dataset.field)));

  const out = $('#command');
  out.textContent = `curl -sSL ${SCRIPT} \\\n  | bash -s --`;
  let width = 13;
  for (const [flag, value, example] of flags) {
    const text = value ? `${flag} ${value}` : flag;
    if (width + text.length > 74) {
      out.append(' \\\n     ');
      width = 5;
    }
    width += text.length + 1;
    out.append(` ${flag}`);
    if (!value) continue;
    out.append(' ');
    const el = document.createElement(example ? 'mark' : 'span');
    el.textContent = value;
    out.append(el);
  }
  $('#copy-command').dataset.copy = out.textContent;
  $('#hint').textContent = flags.some((f) => f[2]) ? `Fill in the marked parts. ${hint}` : hint;
}
form.addEventListener('input', build);
form.addEventListener('submit', (e) => e.preventDefault());
build();

// ---------- the assistant's levels, the same rules as in the panel ----------
const RULES = { look: ['runs', 'no', 'no'], ask: ['runs', 'asks', 'asks'], edit: ['runs', 'runs', 'asks'], full: ['runs', 'runs', 'runs'] };
const SAY = { runs: 'does it', asks: 'asks you first', no: "won't" };
function verdicts() {
  const level = $('.level-pick input:checked').value;
  $$('#verdicts div').forEach((d) => {
    const v = RULES[level][d.dataset.risk];
    const dd = $('dd', d);
    dd.textContent = SAY[v];
    dd.dataset.v = v;
  });
}
$('.level-pick').addEventListener('change', verdicts);
verdicts();
