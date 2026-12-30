// The assistant's drawer in a real Chrome, against web/dev/mock-server.mjs: it sits right under the
// top bar with and without an announcement on top of the page, scrolled or not, in every top bar
// layout and on every screen; and messages and the bar's own menus stay clear of it. Pictures go to $OUT.
//
//     cd web && npm ci && npm run build && npm i --no-save playwright-core && node ../tests/ui/assistant.mjs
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
const PORT = 8300;
const URL_ = `http://127.0.0.1:${PORT}/`;
const mock = spawn(process.execPath, ['dev/mock-server.mjs'], { cwd: web, env: { ...process.env, MOCK_DIST: '1', MOCK_PORT: String(PORT), MOCK_AUTOLOGIN: '1', MOCK_SERVERS: '40' }, stdio: ['ignore', 'ignore', 'inherit'] });
for (let i = 0; !(await fetch(URL_).then((r) => r.ok, () => false)); i++) {
  if (i > 50) throw new Error('the mock panel did not start');
  await new Promise((r) => setTimeout(r, 200));
}

const browser = await chromium.launch({ channel: 'chrome' });
const SIZES = {
  wide: { viewport: { width: 1440, height: 900 } },
  laptop: { viewport: { width: 1100, height: 800 } },
  tablet: { viewport: { width: 800, height: 1000 }, hasTouch: true },
  phone: { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true },
};
const SHORT = 'Maintenance on Sunday, 02:00 to 04:00.';
const LONG = 'The node in Frankfurt moves to new hardware on Sunday between 02:00 and 04:00. Your servers stop for a few minutes while their files are copied, then start again by themselves. Backups made before Saturday evening are kept, so nothing is lost.';
const OVERVIEW = { levels: ['look', 'ask', 'edit', 'full'], connections: [{ id: 'c1', provider: 'openai', name: 'My key', shared: false, own: true, models: [{ id: 'm1', name: 'Model one' }] }], can_connect: true, can_share: true, chatgpt: false, mcp: null };

async function open(size, look = {}) {
  const ctx = await browser.newContext(SIZES[size]);
  await ctx.route('**/api/ribbon/config', (r) => r.fulfill({ json: { name: 'Ribbon', locale: 'en', version: '0.1.0', assistant: 'everyone', recaptcha: { enabled: false, site_key: '' }, look } }));
  await ctx.route('**/api/client/assistant', (r) => r.fulfill({ json: OVERVIEW }));
  // Sending fails, which brings up a message in the corner.
  await ctx.route('**/api/client/assistant/chats', (r) => r.fulfill(r.request().method() === 'POST' ? { status: 500, json: { errors: [{ code: 'Error', status: '500', detail: 'The AI did not answer.' }] } } : { json: { data: [] } }));
  const page = await ctx.newPage();
  page.on('pageerror', (e) => check('no errors on the page', false, String(e)));
  await page.goto(URL_);
  await page.waitForSelector('.sv-card .sv-fact');
  return page;
}
const toggle = async (page) => {
  await page.locator('.topbar').getByRole('button', { name: 'Assistant' }).click();
  await page.waitForSelector('.ai-composer');
  await page.waitForTimeout(350);
};
/** Where things are in the window. */
const sit = (page) =>
  page.evaluate(() => {
    const box = (sel) => {
      const r = document.querySelector(sel)?.getBoundingClientRect();
      return r && r.width ? { left: Math.round(r.left), top: Math.round(r.top * 10) / 10, right: Math.round(r.right), bottom: Math.round(r.bottom * 10) / 10 } : null;
    };
    return { w: innerWidth, h: innerHeight, scroll: Math.round(scrollY), notice: box('.site-notice'), bar: box('.topbar'), drawer: box('.ai-drawer'), composer: box('.ai-composer'), toast: box('.toast'), page: box('.section .container'), side: document.documentElement.scrollWidth - innerWidth };
  });
/** What is wrong with where the drawer sits, if anything. */
function wrong(s, nav) {
  const bad = [];
  const rail = nav === 'rail' && s.w > 900;
  const line = s.w <= 640 ? 0 : rail ? Math.max(0, s.notice?.bottom ?? 0) : s.bar.bottom;
  // The bars that float have their 2px of air under them.
  if (s.drawer.top < line - 0.5 || s.drawer.top > line + 2.5) bad.push(`top ${s.drawer.top}, should be ${line}`);
  if (Math.abs(s.drawer.bottom - s.h) > 0.5) bad.push(`bottom ${s.drawer.bottom} of ${s.h}`);
  if (s.drawer.right !== s.w) bad.push(`right ${s.drawer.right} of ${s.w}`);
  if (s.composer.bottom > s.h + 0.5) bad.push(`the box to write in ends at ${s.composer.bottom} of ${s.h}`);
  if (s.w >= 1440 && s.page.right > s.drawer.left) bad.push(`the page goes on under it, to ${s.page.right} of ${s.drawer.left}`);
  if (s.side > 0) bad.push(`the page is ${s.side}px too wide`);
  return bad;
}
const scrollTo = async (page, y) => {
  await page.evaluate((to) => scrollTo(0, to), y);
  await page.waitForTimeout(120);
};
const shot = (page, name) => page.screenshot({ path: `${OUT}/assistant-${name}.png` });

try {
  const cases = [];
  for (const nav of ['bar', 'floating', 'islands', 'centered', 'rail'])
    for (const [kind, notice] of [['plain', ''], ['short', SHORT], ['long', LONG]])
      for (const size of nav === 'bar' ? ['wide', 'laptop', 'tablet', 'phone'] : ['wide', 'laptop']) cases.push([nav, kind, notice, size]);
  const one = async ([nav, kind, notice, size]) => {
    const name = `${nav}, ${kind} announcement, ${size}`;
    const page = await open(size, { nav, notice, noticeKind: 'warn' });
    await toggle(page);
    const top = await sit(page);
    check(`${name}: it is there`, !!top.notice === !!notice, top);
    console.log(`INFO ${name} ${JSON.stringify(top)}`);
    for (const y of notice ? [0, 20, 700, 0] : [0, 700]) {
      await scrollTo(page, y);
      const s = await sit(page);
      check(`${name}, scrolled ${y}: the drawer is in place`, s.scroll === y && !wrong(s, nav).length, [wrong(s, nav), s]);
      if (y === 0 || y === 20) await shot(page, `${nav}-${kind}-${size}-${y}`);
    }
    if (notice && size !== 'phone') {
      await page.getByRole('status').filter({ hasText: notice }).getByRole('button', { name: 'Dismiss' }).click();
      await page.waitForTimeout(120);
      const s = await sit(page);
      check(`${name}, closed: the drawer moves up with the bar`, !s.notice && !wrong(s, nav).length, [wrong(s, nav), s]);
    }
    await page.context().close();
  };
  const queue = [...cases];
  await Promise.all(Array.from({ length: 5 }, async () => { while (queue.length) await one(queue.shift()); }));

  // Turning a tablet makes the announcement take more or fewer lines.
  const turned = await open('laptop', { notice: LONG });
  await toggle(turned);
  for (const width of [700, 1000]) {
    await turned.setViewportSize({ width, height: 800 });
    await turned.waitForTimeout(150);
    const s = await sit(turned);
    check(`window made ${width} wide: the drawer is in place`, !wrong(s, 'bar').length, [wrong(s, 'bar'), s]);
  }
  await turned.context().close();

  // A message in the corner: it doesn't move the drawer and stays off the box one writes in.
  for (const size of Object.keys(SIZES)) {
    const page = await open(size);
    await toggle(page);
    const before = await sit(page);
    await page.locator('.ai-box textarea').fill('Hello');
    await page.keyboard.press('Enter');
    await page.waitForSelector('.toast');
    await page.waitForTimeout(400);
    const s = await sit(page);
    check(`message, ${size}: the drawer stays where it is`, JSON.stringify(s.drawer) === JSON.stringify(before.drawer) && !wrong(s, 'bar').length, [before, s]);
    const apart = s.toast.right <= s.composer.left || s.toast.bottom <= s.composer.top;
    check(`message, ${size}: off the box to write in, and on the screen`, apart && s.toast.left >= 0 && s.toast.right <= s.w, s);
    await shot(page, `message-${size}`);
    await page.context().close();
  }

  // The bell and the account open over the drawer, not under it.
  for (const nav of ['bar', 'floating', 'islands', 'centered', 'rail'])
    for (const size of nav === 'bar' ? ['wide', 'laptop', 'tablet'] : ['laptop']) {
      const page = await open(size, { nav });
      await toggle(page);
      for (const [label, menu] of [[/^Recent activity/, '.activity-menu'], ['Account menu', '.account-menu']]) {
        await page.locator('.topbar').getByRole('button', { name: label }).click();
        await page.waitForSelector(menu);
        await page.waitForTimeout(250);
        const hidden = await page.evaluate((sel) => {
          const r = document.querySelector(sel).getBoundingClientRect();
          return [0.05, 0.5, 0.95].flatMap((x) => [0.1, 0.5, 0.9].map((y) => document.elementFromPoint(r.left + r.width * x, r.top + r.height * y))).filter((el) => !el?.closest(sel)).map((el) => el?.className ?? 'off the screen');
        }, menu);
        check(`${nav}, ${size}: ${menu.slice(1)} is on top`, !hidden.length, hidden);
        await shot(page, `${menu.slice(1)}-${nav}-${size}`);
        await page.locator('.topbar').getByRole('button', { name: label }).click();
        await page.waitForSelector(menu, { state: 'detached' });
      }
      await page.context().close();
    }
} catch (e) {
  check('ran to the end', false, String(e.stack || e));
} finally {
  await browser.close();
  mock.kill();
}
console.log(`\n${failed} failed, pictures in ${OUT}`);
process.exit(failed ? 1 : 0);
