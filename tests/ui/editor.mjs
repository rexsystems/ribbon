// The colors in the file editor in a real Chrome, against web/dev/mock-server.mjs: the files people
// open most on a game server, in the dark, light and a custom theme, each with words that must have
// a given color. Pictures go to $OUT.
//
//     cd web && npm ci && npm run build && npm i --no-save playwright-core && node ../tests/ui/editor.mjs
import { spawn } from 'node:child_process';
import { mkdirSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const web = fileURLToPath(new URL('../../web/', import.meta.url));
const need = createRequire(web);
const { chromium } = need('playwright-core');
const OUT = process.env.OUT || '/tmp/ribbon-ui';
mkdirSync(OUT, { recursive: true });
let failed = 0;
const check = (name, ok, detail = '') => {
  console.log(`${ok ? 'PASS' : 'FAIL'} ${name}${ok ? '' : `  [${JSON.stringify(detail)}]`}`);
  if (!ok) failed++;
};
const PORT = 8400;
const URL_ = `http://127.0.0.1:${PORT}`;
const mock = spawn(process.execPath, ['dev/mock-server.mjs'], { cwd: web, env: { ...process.env, MOCK_DIST: '1', MOCK_PORT: String(PORT), MOCK_AUTOLOGIN: '1' }, stdio: ['ignore', 'ignore', 'inherit'] });
for (let i = 0; !(await fetch(URL_).then((r) => r.ok, () => false)); i++) {
  if (i > 50) throw new Error('the mock panel did not start');
  await new Promise((r) => setTimeout(r, 200));
}

// Name of the file, its text, and [text on the page, the color it must have (a --syn-* name or another variable)].
const FILES = [
  ['server.properties', '#Minecraft server properties\nmax-players=20\nmotd=A Ribbon Server\nonline-mode=true\nlevel-seed=\nserver-ip=0.0.0.0\n', [['#Minecraft server properties', 'comment'], ['max-players', 'property'], ['20', 'number'], ['motd', 'property'], ['A Ribbon Server', 'string'], ['true', 'number'], ['0.0.0.0', 'string']]],
  ['eula.txt', '#By changing the setting below\neula=true\n', [['eula', 'property'], ['true', 'number']]],
  ['.env', '# secrets\nexport PORT=8080\nNAME="my bot"\nURL=http://${HOST}/x\n', [['# secrets', 'comment'], ['export', 'keyword'], ['PORT', 'property'], ['8080', 'number'], ['"my bot"', 'string'], ['${HOST}', 'function']]],
  ['php.ini', '; note\n[mail]\nhost = localhost\nport = 25 ; smtp\n', [['; note', 'comment'], ['[mail]', 'keyword'], ['host', 'property'], ['localhost', 'string'], ['25', 'number'], ['; smtp', 'comment']]],
  ['server.cfg', '// Counter-Strike\nhostname "My server"\nsv_cheats 0\n', [['// Counter-Strike', 'comment'], ['hostname', 'property'], ['"My server"', 'string'], ['sv_cheats', 'property'], ['0', 'number']]],
  ['forge.cfg', 'general {\n    # On or off\n    B:enabled=true\n    I:range=16\n}\n', [['general', 'property'], ['# On or off', 'comment'], ['enabled', 'property'], ['true', 'number'], ['16', 'number']]],
  ['bukkit.yml', '# main\nsettings:\n  allow-end: true\n  throttle: 4000\n  shutdown-message: Server closed\n  name: "x y"\n  worlds:\n    - world_nether\n', [['# main', 'comment'], ['settings', 'property'], ['true', 'number'], ['4000', 'number'], ['Server closed', 'string'], ['"x y"', 'string'], ['world_nether', 'string']]],
  ['config.yml.old', 'lang: en\n', [['lang', 'property'], ['en', 'string']]],
  ['ops.json', '[\n  { "name": "Alex", "level": 4, "bypass": false }\n]\n', [['"name"', 'property'], ['"Alex"', 'string'], ['4', 'number'], ['false', 'number']]],
  ['mod.json5', '{\n  // note\n  "size": 3,\n  name: 1,\n  "on": true\n}\n', [['// note', 'comment'], ['"size"', 'property'], ['name', 'property'], ['3', 'number'], ['true', 'number']]],
  ['velocity.toml', '# proxy\nbind = "0.0.0.0:25577"\nplayers = 500\nonline = true\n', [['# proxy', 'comment'], ['bind', 'property'], ['"0.0.0.0:25577"', 'string'], ['500', 'number'], ['true', 'number']]],
  ['latest.log', '[12:00:01] [Server thread/INFO]: Done (3.2s)!\n[12:00:02] [Server thread/WARN]: Slow\n[12:00:03] [Server thread/ERROR]: Broken\njava.lang.NullPointerException: x\n\tat a.b.C.d(C.java:1)\n', [['INFO', 'string'], ['WARN', 'number'], ['ERROR', '--danger'], ['java.lang.NullPointerException', '--danger']]],
  ['start.sh', '#!/bin/bash\n# go\nif [ -f a ]; then echo "hi"; fi\n', [['# go', 'comment'], ['if', 'keyword'], ['echo', 'function'], ['"hi"', 'string']]],
  ['index.js', '// bot\nconst a = login("x", 5);\n', [['// bot', 'comment'], ['const', 'keyword'], ['login', 'function'], ['"x"', 'string'], ['5', 'number']]],
  ['index.ts', 'const a: string = "x";\n', [['const', 'keyword'], ['string', 'type'], ['"x"', 'string']]],
  ['main.py', 'def run():\n    return "x"  # c\n', [['def', 'keyword'], ['return', 'keyword'], ['"x"', 'string'], ['# c', 'comment']]],
  ['init.lua', '-- c\nlocal x = "a"\n', [['-- c', 'comment'], ['local', 'keyword'], ['"a"', 'string']]],
  ['shop.sk', 'on join:\n    # hi\n    set {coins} to 5\n    send "Welcome" to player\n', [['on', 'type'], ['# hi', 'comment'], ['set', 'keyword'], ['{coins}', 'property'], ['5', 'number'], ['"Welcome"', 'string']]],
  ['Main.java', 'public class Main {\n  // c\n  String s = "x";\n}\n', [['public', 'keyword'], ['// c', 'comment'], ['"x"', 'string']]],
  ['Main.kt', 'fun main() { val s = "x" }\n', [['fun', 'keyword'], ['"x"', 'string']]],
  ['build.gradle', 'def v = "1.0" // c\n', [['def', 'keyword'], ['"1.0"', 'string'], ['// c', 'comment']]],
  ['Plugin.cs', 'using System;\nclass P { string s = "x"; }\n', [['using', 'keyword'], ['class', 'keyword'], ['"x"', 'string']]],
  ['mod.cpp', '// c\nreturn "x";\n', [['// c', 'comment'], ['return', 'keyword'], ['"x"', 'string']]],
  ['main.go', 'package main\nvar s = "x"\n', [['package', 'keyword'], ['"x"', 'string']]],
  ['main.rs', 'fn main() { let s = "x"; }\n', [['fn', 'keyword'], ['let', 'keyword']]],
  ['bot.rb', 'def run\n  "x"\nend\n', [['def', 'keyword'], ['"x"', 'string']]],
  ['dump.sql', "SELECT 'x' -- c\n", [['SELECT', 'keyword'], ["'x'", 'string']]],
  ['run.ps1', '# c\nif ($a) { "x" }\n', [['# c', 'comment'], ['if', 'keyword']]],
  ['nginx.conf', '# c\nserver {\n  listen 80;\n}\n', [['# c', 'comment'], ['listen', 'keyword']]],
  ['pom.xml', '<a b="c">t</a><!-- n -->\n', [['a', 'type'], ['b', 'property'], ['"c"', 'string'], ['<!-- n -->', 'comment']]],
  ['index.html', '<p class="x">t</p>\n', [['p', 'type'], ['class', 'property'], ['"x"', 'string']]],
  ['style.css', 'a { color: red; } /* c */\n', [['a', 'type'], ['color', 'property'], ['/* c */', 'comment']]],
  ['README.md', '# Title\ntext **bold**\n', [['Title', 'keyword']]],
  ['Dockerfile', '# c\nFROM debian\nRUN echo "x"\n', [['# c', 'comment'], ['FROM', 'keyword'], ['"x"', 'string']]],
];
// A config long enough for CodeMirror to keep what it read of it before (over 4 KB), like Lilac's.
const LILAC = `# Lilac configuration. Messages use MiniMessage,
# and legacy &-codes work too.

# Address and port players connect to.
bind: 0.0.0.0:25565

# Check accounts with Mojang. Turn off only for testing.
online-mode: false
# Send the player's IP to Mojang.
prevent-proxy-connections: false

# Server list.
motd:
  - "<gray>One</gray>"
  # The second line
  - "<gray>Two</gray>"
max-players: 2026

servers:
  lobby: 127.0.0.1:25566

  # The game itself
  survival: 127.0.0.1:25567
${Array.from({ length: 60 }, (_, i) => `
# Section number ${i}, with a few words about it.
section-${i}:
  enabled: true

  # How many at once
  limit: ${i}
  message: Hello number ${i}, welcome back
`).join('')}`;
// The parsers alone: read a part of a file and then the rest, or change a letter, and no comment may get lost.
{
  const from = (name) => import(need.resolve(name).replace('index.cjs', 'index.js'));
  const { keepComments } = await import(new URL('src/components/editor/comments.ts', new URL('../../web/', import.meta.url)));
  const { TreeFragment } = await from('@lezer/common');
  const many = (one) => Array.from({ length: 60 }, (_, i) => one(i)).join('');
  const JS = `// The bot\nconst a = 1;\n// Second\nconst b = 2;\nfunction main() {\n\n  // First in the block\n  start(1);\n  // Next\n${many((i) => `  // Step ${i}\n  if (a > ${i}) {\n    // Inside ${i}\n    call(${i}, "some words to make it longer");\n    done(${i});\n  }\n`)}}\n`;
  const PY = `# The bot\nimport os\n# Second\nimport sys\n\ndef main():\n    # First in the block\n    start(1)\n    # Next\n${many((i) => `    # Step ${i}\n    if a > ${i}:\n        # Inside ${i}\n        call(${i}, "some words to make it longer")\n        done(${i})\n`)}\n`;
  const CSS = `/* The page */\na { color: red; }\n/* Second */\nb { color: blue; }\n${many((i) => `/* Part ${i} */\n.part-${i} {\n  /* Inside ${i} */\n  color: red;\n  /* Then ${i} */\n  background: blue;\n}\n`)}`;
  const LANGS = {
    YAML: [(await from('@codemirror/lang-yaml')).yaml(), /^#/, LILAC],
    JavaScript: [(await from('@codemirror/lang-javascript')).javascript({ jsx: true }), /^\/[/*]/, JS],
    TypeScript: [(await from('@codemirror/lang-javascript')).javascript({ typescript: true }), /^\/[/*]/, JS],
    Python: [(await from('@codemirror/lang-python')).python(), /^#/, PY],
    CSS: [(await from('@codemirror/lang-css')).css(), /^\/\*/, CSS],
  };
  const read = (tree, text) => {
    const out = [];
    tree.iterate({ enter: (n) => { if (/Comment$/.test(n.name)) out.push(text.slice(n.from, n.to)); } });
    return out;
  };
  const lost = (parser, tree, text) => {
    const have = new Set(read(tree, text));
    return read(parser.parse(text), text).filter((c) => !have.has(c));
  };
  const parts = (parser, doc) => {
    const bad = [];
    for (let stop = 40; stop < doc.length; stop += 97) {
      const half = parser.startParse(doc);
      let tree = null;
      while (!tree && half.parsedPos < stop) tree = half.advance();
      if (!tree) half.stopAt(half.parsedPos);
      while (!tree) tree = half.advance();
      const gone = lost(parser, parser.parse(doc, TreeFragment.addTree(tree, [], true)), doc);
      if (gone.length) bad.push([stop, ...gone]);
    }
    return bad;
  };
  const typing = (parser, doc) => {
    const bad = [];
    const whole = TreeFragment.addTree(parser.parse(doc));
    for (let at = 0; at < doc.length; at += 37) {
      const text = `${doc.slice(0, at)}x${doc.slice(at)}`;
      const gone = lost(parser, parser.parse(text, TreeFragment.applyChanges(whole, [{ fromA: at, toA: at, fromB: at, toB: at + 1 }])), text);
      if (gone.length) bad.push([at, ...gone]);
    }
    return bad;
  };
  for (const [name, [support, comment, doc]] of Object.entries(LANGS)) {
    const plain = support.language.parser;
    const { parser } = keepComments(support, comment).language;
    check(`${name}: the test has comments`, read(plain.parse(doc), doc).length > 60, read(plain.parse(doc), doc).length);
    const [p, t] = [parts(parser, doc), typing(parser, doc)];
    check(`${name} read in two parts: every comment`, !p.length, [p.length, ...p.slice(0, 4)]);
    check(`${name} after typing a letter: every comment`, !t.length, [t.length, ...t.slice(0, 4)]);
    const what = (bad) => `${bad.length} (${[...new Set(bad.flatMap((b) => b.slice(1)))].slice(0, 3).join(', ')})`;
    console.log(`INFO ${name} with the parser as it comes, times a comment is lost: in parts ${what(parts(plain, doc))}, typing ${what(typing(plain, doc))}`);
  }
}

const CUSTOM = { accent: '#7c6cf2', hue: 255, tint: 45, nav: 'floating', fill: 'glow', c1: '#7c6cf2', c2: '#2aa7a0', strength: 45, panels: 70, radius: 14, density: 'roomy', fontSize: 16 };
const THEMES = { dark: ['dark', {}], light: ['light', {}], 'custom dark': ['dark', CUSTOM], 'custom light': ['light', CUSTOM] };

const BIG = Array.from({ length: 19_000 }, (_, i) => (i % 4 ? `  key-${i}: some value ${i}` : `group-${i}:`)).join('\n');

const browser = await chromium.launch({ channel: 'chrome' });
async function context([theme, look]) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  await ctx.addInitScript((t) => localStorage.setItem('rx-theme', t), theme);
  await ctx.route('**/api/ribbon/config', (r) => r.fulfill({ json: { name: 'Ribbon', locale: 'en', version: '0.1.0', recaptcha: { enabled: false, site_key: '' }, look } }));
  await ctx.route('**/files/contents*', (r) => {
    const name = new URL(r.request().url()).searchParams.get('file').split('/').pop();
    return r.fulfill({ contentType: 'text/plain', body: name === 'lilac.yml' ? LILAC : name === 'big.yml' ? BIG : (FILES.find((f) => f[0] === name)?.[1] ?? '') });
  });
  return ctx;
}
async function open(ctx, name) {
  const page = await ctx.newPage();
  page.on('pageerror', (e) => check(`${name}: no errors on the page`, false, String(e)));
  await page.goto(`${URL_}/server/1a7ce997/files/edit?file=${encodeURIComponent(`/${name}`)}`);
  await page.waitForSelector('.cm-content .cm-line');
  return page;
}
/** The words that don't have the color they should, and the ones hard to read. */
const wrong = (page, words) =>
  page.evaluate((words) => {
    const canvas = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
    const rgb = (c) => { canvas.clearRect(0, 0, 1, 1); canvas.fillStyle = c; canvas.fillRect(0, 0, 1, 1); return [...canvas.getImageData(0, 0, 1, 1).data].slice(0, 3); };
    const lum = (c) => c.map((v) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)).reduce((n, v, i) => n + v * [0.2126, 0.7152, 0.0722][i], 0);
    const content = document.querySelector('.cm-content');
    const probe = document.body.appendChild(document.createElement('i'));
    const named = (v) => { probe.style.color = `var(${v})`; return rgb(getComputedStyle(probe).color); };
    const plain = rgb(getComputedStyle(content).color);
    const back = lum(rgb(getComputedStyle(document.querySelector('.cm-editor')).backgroundColor));
    const texts = [];
    const walk = document.createTreeWalker(content, NodeFilter.SHOW_TEXT);
    while (walk.nextNode()) texts.push(walk.currentNode);
    const out = [];
    for (const [word, color] of words) {
      const want = named(color.startsWith('--') ? color : `--syn-${color}`);
      const found = texts.filter((n) => n.data.trim() === word).map((n) => rgb(getComputedStyle(n.parentElement).color));
      if (!found.some((c) => String(c) === String(want))) out.push(`${word}: ${found.length ? `${found[0]}${String(found[0]) === String(plain) ? ' (the plain text color)' : ''}` : 'not a word of its own, no color'}, not ${color} ${want}`);
      const l = lum(want);
      const ratio = (Math.max(l, back) + 0.05) / (Math.min(l, back) + 0.05);
      if (ratio < 3) out.push(`${word}: hard to read, ${ratio.toFixed(1)}`);
    }
    probe.remove();
    return out;
  }, words);
const settled = async (page, words) => {
  let bad;
  for (let i = 0; i < 20; i++) {
    bad = await wrong(page, words);
    if (!bad.length) break;
    await page.waitForTimeout(100);
  }
  return bad;
};

/** The colors of the text that the minimap doesn't show, by name. */
const missing = (page, names) =>
  page.evaluate((names) => {
    const canvas = document.querySelector('.cm-minimap-inner canvas');
    if (!canvas?.width) return ['no minimap'];
    const { data } = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height);
    const seen = new Set();
    for (let i = 0; i < data.length; i += 4) if (data[i + 3] > 150) seen.add((data[i] << 16) | (data[i + 1] << 8) | data[i + 2]);
    const probe = document.body.appendChild(document.createElement('i'));
    const out = names.filter((n) => {
      probe.style.color = `var(--syn-${n})`;
      const [r, g, b] = getComputedStyle(probe).color.match(/\d+/g).map(Number);
      return ![...seen].some((c) => Math.abs((c >> 16) - r) < 4 && Math.abs(((c >> 8) & 255) - g) < 4 && Math.abs((c & 255) - b) < 4);
    });
    probe.remove();
    return out.length ? [...out, `shows ${[...seen].slice(0, 6).map((c) => c.toString(16))}`] : [];
  }, names);
const mapped = async (page, names) => {
  let bad;
  for (let i = 0; i < 20; i++) {
    bad = await missing(page, names);
    if (!bad.length) break;
    await page.waitForTimeout(100);
  }
  return bad;
};
/** Comments on the screen without the comment color. */
const pale = (page) =>
  page.evaluate(() => {
    const probe = document.body.appendChild(document.createElement('i'));
    probe.style.color = 'var(--syn-comment)';
    const want = getComputedStyle(probe).color;
    probe.remove();
    return [...document.querySelectorAll('.cm-content .cm-line')].filter((l) => /^\s*#/.test(l.textContent) && ![...l.querySelectorAll('span')].some((s) => s.textContent.startsWith('#') && getComputedStyle(s).color === want)).map((l) => l.textContent);
  });

try {
  for (const [theme, look] of Object.entries(THEMES)) {
    const ctx = await context(look);
    const queue = [...FILES];
    await Promise.all(
      Array.from({ length: 5 }, async () => {
        while (queue.length) {
          const [name, , words] = queue.shift();
          const page = await open(ctx, name);
          const bad = await settled(page, words);
          check(`${theme}, ${name}: colored`, !bad.length, bad);
          if (['server.properties', 'bukkit.yml', 'latest.log', 'index.js'].includes(name)) await page.screenshot({ path: `${OUT}/editor-${theme.replace(' ', '-')}-${name}.png` });
          await page.close();
        }
      })
    );
    await ctx.close();
  }

  const ctx = await context(THEMES.dark);
  const page = await open(ctx, 'server.properties');
  await page.locator('.cm-content').click();
  await page.keyboard.press('Control+End');
  await page.keyboard.type('pvp=false');
  const typed = await settled(page, [['pvp', 'property'], ['false', 'number']]);
  check('typed text is colored too', !typed.length, typed);
  await page.close();

  // The minimap has the colors of the text, without anything typed first.
  const YAML = ['comment', 'property', 'string', 'number'];
  for (const [theme, look] of Object.entries(THEMES)) {
    const c = await context(look);
    for (const [name, names] of [['lilac.yml', YAML], ['server.properties', YAML], ['index.js', ['keyword', 'string', 'number']]]) {
      const p = await open(c, name);
      const bad = await mapped(p, names);
      check(`${theme}, ${name}: the minimap is colored`, !bad.length, bad);
      if (name === 'lilac.yml') await p.screenshot({ path: `${OUT}/editor-minimap-${theme.replace(' ', '-')}.png` });
      await p.close();
    }
    await c.close();
  }
  {
    const p = await open(ctx, 'lilac.yml');
    await mapped(p, YAML);
    await p.locator('.topbar').getByRole('button', { name: 'Switch to light theme' }).click();
    const light = await mapped(p, YAML);
    check('the minimap follows a switch of the theme', !light.length, light);
    await p.close();
    const q = await open(ctx, 'notes.txt');
    await q.locator('.cm-content').click();
    await q.keyboard.type('# hello');
    await q.keyboard.press('Enter');
    await q.keyboard.type('a: 5');
    await q.locator('.editor-status').getByLabel('Language').click();
    await q.getByRole('option', { name: 'YAML' }).click();
    const picked = await mapped(q, ['comment', 'property', 'number']);
    check('the minimap follows a language picked by hand', !picked.length, picked);
    await q.close();
  }

  // Comments keep their color on a slow computer, which reads the file in parts, and while typing.
  {
    const lost = new Set();
    for (const rate of [1, 4, 8, 12, 16, 20]) {
      const p = await open(ctx, 'server.properties');
      const cdp = await ctx.newCDPSession(p);
      await cdp.send('Emulation.setCPUThrottlingRate', { rate });
      await p.goto(`${URL_}/server/1a7ce997/files/edit?file=%2Flilac.yml`);
      await p.waitForSelector('.cm-content .cm-line');
      await settled(p, [['online-mode', 'property']]);
      await p.waitForTimeout(600);
      for (const l of await pale(p)) lost.add(`${rate}x slower: ${l}`);
      await p.close();
    }
    check('lilac.yml: every comment is colored, on slow computers too', !lost.size, [...lost]);
    const p = await open(ctx, 'lilac.yml');
    await settled(p, [['online-mode', 'property']]);
    await p.locator('.cm-content').click();
    await p.keyboard.press('Control+End');
    await p.keyboard.type('# end');
    await p.keyboard.press('Control+Home');
    await p.waitForTimeout(500);
    const after = await pale(p);
    check('lilac.yml: every comment is colored after typing', !after.length, after);
    await p.close();
  }

  // A big file, the longest that still has a minimap: opening it and typing in it stay quick.
  {
    const p = await open(ctx, 'big.yml');
    const bad = await mapped(p, ['property', 'string']);
    check('big.yml: the minimap is colored', !bad.length, bad);
    await p.waitForTimeout(1500);
    await p.evaluate(() => {
      window.slow = [];
      new PerformanceObserver((l) => window.slow.push(...l.getEntries().map((e) => Math.round(e.duration)))).observe({ type: 'longtask', buffered: true });
    });
    await p.waitForTimeout(200);
    const opening = await p.evaluate(() => window.slow.splice(0));
    await p.locator('.cm-content').click();
    await p.keyboard.type('hello world', { delay: 120 });
    await p.waitForTimeout(500);
    const typing = await p.evaluate(() => window.slow);
    console.log(`INFO big.yml, 19000 lines: long tasks in ms while opening ${JSON.stringify(opening)}, while typing 11 letters ${JSON.stringify(typing)}`);
    await p.close();
  }

  // After an update of the panel, an open tab asks for files that are gone.
  const old = await open(ctx, 'notes.txt');
  await old.route('**/assets/*.js', (r) => r.abort());
  await old.locator('.editor-status').getByLabel('Language').click();
  await old.getByRole('option', { name: 'YAML' }).click();
  const told = await old.getByText('The colors for this file could not be loaded').waitFor({ timeout: 5000 }).then(() => true, () => false);
  check('says so when the colors cannot be loaded', told);
  await ctx.close();
} finally {
  await browser.close();
  mock.kill();
}
console.log(failed ? `${failed} failed` : 'All good');
process.exit(failed ? 1 : 0);
