const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];
document.documentElement.classList.add('js');

// ---------- the ribbon ----------
/** Points on a round bend, so it never gets tighter than `r`. Degrees, 0 is right. */
const bend = (x, y, r, from, to, z0, z1) =>
  Array.from({ length: 6 }, (_, i) => {
    const f = i / 5;
    const g = ((from + (to - from) * f) * Math.PI) / 180;
    return [x + r * Math.cos(g), y + r * Math.sin(g), z0 + (z1 - z0) * f];
  });

const hero = ribbon($('#ribbon'), {
  width: 0.27,
  fly: 2.7,
  path: (a) => {
    if (a < 0.8) return [[-a - 0.3, -0.36, -0.1], [-a * 0.5, -0.5, 0.05], ...bend(a - 0.24, -0.6, 0.2, 100, -90, 0.2, -0.35), [-0.02, -0.83, -0.35], [-a * 0.55, -0.88, -0.2], [-a - 0.02, -0.8, -0.05]];
    const x = a - 0.33; // the big bend stays near the right edge
    return [[-a - 0.4, -0.5, -0.3], [-a * 0.72, -0.66, -0.2], [x - 0.98, -0.46, 0], [x - 0.5, 0.04, 0.18], ...bend(x, 0.36, 0.27, 156, -80, 0.3, -0.5), [x - 0.35, -0.14, -0.72], ...bend(x - 0.42, -0.52, 0.32, 118, 300, -0.75, -0.1), [x + 0.12, -0.68, 0.12], [x + 0.36, -0.34, 0.2]];
  },
  turn: (s) => 1.3 + 0.4 * Math.sin(s * 11 + 0.6),
  scroll: () => Math.min(1, scrollY / innerHeight) * 0.6,
});
if (hero) $('#again').addEventListener('click', () => hero.cast());
else $('#again').remove();

ribbon($('#ribbon-end'), {
  width: 0.24,
  fly: 2.4,
  when: 0.35,
  path: (a) => {
    if (a < 0.8) return [[a + 0.3, -0.2, -0.2], [a * 0.5, -0.42, 0.05], ...bend(-a + 0.26, -0.62, 0.2, 80, 270, 0.2, -0.3), [0.05, -0.84, -0.3], [a * 0.6, -0.8, -0.1], [a - 0.06, -0.66, 0]];
    return [[a + 0.4, 0.2, -0.3], [a * 0.6, -0.12, -0.1], [0.42, -0.5, 0.1], ...bend(0, -0.4, 0.31, -70, -330, 0.25, -0.5), [0.2, -0.56, -0.62], [-0.25, -0.76, -0.6], [-a * 0.5, -0.76, -0.35], [-a * 0.72, -0.5, -0.1]];
  },
  turn: (s) => 1.3 + 0.35 * Math.sin(s * 9 + 0.4),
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
