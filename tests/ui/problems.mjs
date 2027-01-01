// What the panel shows when a server crashes or prints an error, in a real Chrome against
// web/dev/mock-server.mjs: a message with a button that has the assistant look at it. It stays until
// it's answered, comes back only when it should, and fits every screen. Pictures go to $OUT.
//
//     cd web && npm ci && npm run build && npm i --no-save playwright-core && node ../tests/ui/problems.mjs
import { spawn } from 'node:child_process';
import { mkdirSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const web = fileURLToPath(new URL('../../web/', import.meta.url));
const { chromium } = createRequire(web)('playwright-core');
const OUT = process.env.OUT || '/tmp/ribbon-ui';
mkdirSync(OUT, { recursive: true });
let failed = 0;
const check = (name, ok, detail = '') => {
  console.log(`${ok ? 'PASS' : 'FAIL'} ${name}${ok ? '' : `  [${JSON.stringify(detail)}]`}`);
  if (!ok) failed++;
};
const PORT = 8310;
const URL_ = `http://127.0.0.1:${PORT}/`;
const mock = spawn(process.execPath, ['dev/mock-server.mjs'], { cwd: web, env: { ...process.env, MOCK_DIST: '1', MOCK_PORT: String(PORT), MOCK_AUTOLOGIN: '1' }, stdio: ['ignore', 'ignore', 'inherit'] });
for (let i = 0; !(await fetch(URL_).then((r) => r.ok, () => false)); i++) {
  if (i > 50) throw new Error('the mock panel did not start');
  await new Promise((r) => setTimeout(r, 200));
}
const servers = (await fetch(`${URL_}api/client`).then((r) => r.json())).data.map((s) => s.attributes);

const browser = await chromium.launch({ channel: 'chrome' });
const SIZES = {
  wide: { viewport: { width: 1440, height: 900 } },
  phone: { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true },
};
const ACCOUNT = { id: 'c1', provider: 'openai', name: 'My key', shared: false, own: true, models: [{ id: 'm1', name: 'Model one' }] };
const at = (min) => new Date(Date.now() - min * 60_000).toISOString();
const crash = (n, min = 1) => ({ server: servers[n].identifier, name: servers[n].name, id: `crash-${min}`, kind: 'crash', at: at(min), title: 'It ran out of memory', more: 0 });
const error = (n, min = 1, title = "Could not load 'plugins/RexShop-1.4.2.jar' in folder 'plugins': org.bukkit.plugin.InvalidDescriptionException: Invalid plugin.yml") => ({ server: servers[n].identifier, name: servers[n].name, id: 'e1', kind: 'error', at: at(min), title, more: 2 });

/** `now` is what the panel answers; tests change it. */
async function open(size, now) {
  const ctx = await browser.newContext(SIZES[size]);
  const sent = [];
  await ctx.route('**/api/ribbon/config', (r) => r.fulfill({ json: { name: 'Ribbon', locale: 'en', version: '0.1.0', ...(now.off ? {} : { assistant: 'everyone' }), recaptcha: { enabled: false, site_key: '' }, look: now.look || {} } }));
  await ctx.route('**/api/client/assistant', (r) => r.fulfill({ json: { levels: ['look', 'ask', 'edit', 'full'], connections: now.accounts ?? [ACCOUNT], can_connect: true, can_share: true, chatgpt: false, mcp: null } }));
  await ctx.route('**/api/client/assistant/problems', (r) => ((now.asked = (now.asked || 0) + 1), r.fulfill({ json: { data: now.problems } })));
  await ctx.route('**/api/client/assistant/chats', (r) => {
    if (r.request().method() !== 'POST') return r.fulfill({ json: { data: [] } });
    const m = r.request().postDataJSON();
    sent.push(m);
    if (now.broken) return r.fulfill({ status: 500, json: { errors: [{ code: 'Error', status: '500', detail: 'The AI did not answer.' }] } });
    return r.fulfill({ json: { id: 'chat1', title: 'Survival crashed', level: m.level, connection: 'c1', model: 'm1', running: false, turns: [{ role: 'user', text: m.text }, { role: 'assistant', text: 'The server had too little memory. I raised it.', thought: '', error: null, model: 'm1', tools: [] }] } });
  });
  const page = await ctx.newPage();
  page.on('pageerror', (e) => check('no errors on the page', false, String(e)));
  await page.goto(URL_);
  await page.waitForSelector('.sv-card .sv-fact');
  await page.waitForTimeout(500);
  return { ctx, page, sent, cards: page.locator('.toast.problem') };
}
/** Coming back to the page asks right away. */
const again = async (page) => {
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await page.waitForTimeout(400);
};
const shot = (page, name) => page.screenshot({ path: `${OUT}/problems-${name}.png` });

try {
  for (const size of Object.keys(SIZES)) {
    const now = { problems: [crash(0), error(1, 5)] };
    const { ctx, page, sent, cards } = await open(size, now);
    check(`${size}: a message for each server`, (await cards.count()) === 2, await cards.count());
    check(`${size}: says what and where`, (await cards.nth(0).innerText()).includes(`${servers[0].name} crashed`) && (await cards.nth(1).innerText()).includes('and 2 more errors'), await cards.allInnerTexts());
    const inside = await page.evaluate(() => [...document.querySelectorAll('.toast.problem, .toast.problem *')].filter((e) => { const r = e.getBoundingClientRect(); return r.width && (r.left < 0 || r.right > innerWidth + 0.5); }).map((e) => e.className));
    check(`${size}: on the screen`, !inside.length, inside);
    await shot(page, size);
    await cards.nth(0).getByRole('button', { name: 'Fix with AI' }).click();
    await page.waitForSelector('.ai-reply');
    check(`${size}: one click asks about that problem`, sent.length === 1 && sent[0].server === servers[0].identifier && sent[0].problem === 'crash-1' && /crashed/.test(sent[0].text) && sent[0].level === 'ask', sent);
    await page.waitForTimeout(400);
    await shot(page, `${size}-asked`);
    const shown = await page.evaluate(() => [...document.querySelectorAll('.toast.problem')].filter((e) => e.getBoundingClientRect().width).length);
    check(`${size}: then it's gone${size === 'phone' ? ', and the others wait behind the chat' : ''}`, shown === (size === 'phone' ? 0 : 1), shown);
    await ctx.close();
  }

  const now = { problems: [error(0)] };
  const { ctx, page, sent, cards } = await open('wide', now);
  await cards.getByRole('button', { name: 'Open console' }).click();
  await page.waitForURL(`**/server/${servers[0].identifier}`);
  check('the console is a click away, and the message stays', (await cards.count()) === 1);
  await cards.getByRole('button', { name: 'Dismiss' }).click();
  check('it can be closed', (await cards.count()) === 0 && !sent.length);
  now.problems = [error(0, 0)];
  await again(page);
  check('the same error stays quiet after that', (await cards.count()) === 0);
  await page.reload();
  await page.waitForTimeout(900);
  check('also on the next visit', (await cards.count()) === 0);
  now.problems = [crash(0, 0)];
  await again(page);
  check('a crash is something new', (await cards.count()) === 1);
  // Asked about, started again, still broken.
  now.problems = [{ ...error(1, 3), id: 'e2' }];
  await again(page);
  await cards.getByRole('button', { name: 'Fix with AI' }).click();
  await page.waitForSelector('.ai-reply');
  check('asked about: gone', (await cards.count()) === 0);
  now.problems = [{ ...error(1, 0), id: 'e2' }];
  await again(page);
  check('back when it happens again', (await cards.count()) === 1);
  now.broken = true;
  await cards.getByRole('button', { name: 'Fix with AI' }).click();
  await page.waitForSelector('.toast.danger');
  check('it stays when asking fails', (await cards.count()) === 1);
  now.problems = [];
  await again(page);
  check('gone when the server is fine', (await cards.count()) === 0);
  await ctx.close();

  const none = await open('wide', { accounts: [], problems: [crash(0)] });
  await none.cards.getByRole('button', { name: 'Fix with AI' }).click();
  await none.page.waitForSelector('.ai-drawer');
  await none.page.waitForTimeout(500);
  check('without an AI account it shows how to get one, and the message waits', !none.sent.length && (await none.cards.count()) === 1 && !(await none.page.locator('.ai-composer').count()));
  await shot(none.page, 'no-account');
  await none.ctx.close();

  const many = await open('wide', { problems: servers.slice(0, 5).map((_, i) => crash(i, i + 1)), look: { mode: 'light' } });
  check('never more than three', (await many.cards.count()) === 3);
  await shot(many.page, 'many');
  await many.ctx.close();

  const offNow = { off: true, problems: [crash(0)] };
  const off = await open('wide', offNow);
  check('nothing while the assistant is off', (await off.cards.count()) === 0 && !offNow.asked);
  await off.ctx.close();
} catch (e) {
  check('ran to the end', false, String(e.stack || e));
} finally {
  await browser.close();
  mock.kill();
}
console.log(`\n${failed} failed, pictures in ${OUT}`);
process.exit(failed ? 1 : 0);
