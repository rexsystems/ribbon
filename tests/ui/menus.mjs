// The menus behind a button (backups, files, players, the top bar, the assistant's chats) in a real
// Chrome, against web/dev/mock-server.mjs: all of a menu shows and can be pressed, also from the last
// row of a table that scrolls; it stays by its button, closes when it should, and its rows do what
// they say. Pictures go to $OUT.
//
//     cd web && npm ci && npm run build && npm i --no-save playwright-core && node ../tests/ui/menus.mjs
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
const PORT = 8500;
const URL_ = `http://127.0.0.1:${PORT}`;
const mock = spawn(process.execPath, ['dev/mock-server.mjs'], { cwd: web, env: { ...process.env, MOCK_DIST: '1', MOCK_PORT: String(PORT), MOCK_AUTOLOGIN: '1', MOCK_SERVERS: '40' }, stdio: ['ignore', 'ignore', 'inherit'] });
for (let i = 0; !(await fetch(URL_).then((r) => r.ok, () => false)); i++) {
  if (i > 50) throw new Error('the mock panel did not start');
  await new Promise((r) => setTimeout(r, 200));
}

const browser = await chromium.launch({ channel: 'chrome' });
const SIZES = {
  wide: { viewport: { width: 1440, height: 900 } },
  low: { viewport: { width: 1100, height: 460 } },
  tablet: { viewport: { width: 800, height: 1000 }, hasTouch: true },
  phone: { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true },
};
const SERVER = `${URL_}/server/1a7ce997`;
const at = (h) => new Date(Date.now() - h * 3600e3).toISOString();
const BACKUPS = [25, 19, 13, 7, 1].map((h, i) => ({ uuid: `b${i}`, is_successful: true, is_locked: false, name: `Backup ${i + 1}`, ignored_files: [], checksum: `sha1:${String(i).repeat(40)}`, bytes: 8e9, created_at: at(h), completed_at: at(h) }));
const NAMES = ['Mara', 'Jonas', 'Alexandru', 'Ioana', 'Steve', 'Herobrine', 'Notch'];
const PLAYERS = { state: 'running', online: { count: NAMES.length, max: 40, players: NAMES.map((name) => ({ uuid: name, name })) }, whitelist_enabled: true, online_mode: true, whitelist: [], ops: [], bans: [], ip_bans: [], known: [] };
const OVERVIEW = { levels: ['look', 'ask', 'edit', 'full'], connections: [{ id: 'c1', provider: 'openai', name: 'My key', shared: false, own: true, models: [{ id: 'm1', name: 'Model one' }] }], can_connect: true, can_share: true, chatgpt: false, mcp: null };
const CHAT = 'Chat number 1 about a server that does not start';
const CHATS = Array.from({ length: 14 }, (_, i) => ({ id: `k${i}`, title: `Chat number ${i + 1} about a server that does not start`, updated_at: at(i), running: false }));

async function open(size, url, look = {}) {
  const ctx = await browser.newContext(SIZES[size]);
  const calls = [];
  const on = (path, fn) => ctx.route(path, (r) => (calls.push(`${r.request().method()} ${new URL(r.request().url()).pathname.replace(/^.*\/(backups|files|players|chats)\b/, '$1')}`), fn(r)));
  await ctx.route('**/api/ribbon/config', (r) => r.fulfill({ json: { name: 'Ribbon', locale: 'en', version: '0.1.0', assistant: 'everyone', recaptcha: { enabled: false, site_key: '' }, look } }));
  await ctx.route('**/api/client/assistant', (r) => r.fulfill({ json: OVERVIEW }));
  await on('**/api/client/assistant/chats**', (r) => (r.request().method() === 'DELETE' ? r.fulfill({ status: 204 }) : r.fulfill({ json: { data: CHATS } })));
  // The page of the players is only there when the server says it has it.
  await ctx.route(/\/api\/client\/servers\/1a7ce997(\?|$)/, async (r) => {
    const json = await (await r.fetch()).json();
    await r.fulfill({ json: { ...json, meta: { ...json.meta, extensions: [{ id: 'players', label: 'Players' }] } } });
  });
  await on('**/extensions/players', (r) => (r.request().method() === 'POST' ? r.fulfill({ status: 204 }) : r.fulfill({ json: PLAYERS })));
  await on(/\/servers\/1a7ce997\/backups(\?|\/|$)/, (r) => {
    const [, uuid, act] = r.request().url().match(/\/backups(?:\/(\w+))?(?:\/(\w+))?/);
    if (!uuid) return r.fulfill({ json: { object: 'list', data: BACKUPS.map((attributes) => ({ object: 'backup', attributes })), meta: { backup_count: 5, pagination: { total: 5, count: 5, per_page: 20, current_page: 1, total_pages: 1, links: {} } } } });
    if (act === 'lock') return r.fulfill({ json: { object: 'backup', attributes: { ...BACKUPS.find((b) => b.uuid === uuid), is_locked: true } } });
    if (act === 'download') return r.fulfill({ json: { object: 'signed_url', attributes: { url: `${URL_}/#downloaded` } } });
    return r.fulfill({ status: 204 });
  });
  await on('**/files/copy', (r) => r.fulfill({ status: 204 }));
  const page = await ctx.newPage();
  page.on('pageerror', (e) => check(`${size} ${url}: no errors on the page`, false, String(e)));
  await page.goto(url);
  return { page, calls };
}
const MENU = '[role="menu"]';
const settle = (page) => page.waitForTimeout(300);
const gone = (page) => page.waitForSelector(MENU, { state: 'detached', timeout: 2000 }).then(() => true, () => false);

/** What is wrong with the open menu, if anything. `all`: every row of it has to show, not only the ones scrolled to. */
const wrong = (page, all = true) =>
  page.evaluate((all) => {
    const bad = [];
    const menu = document.querySelector('[role="menu"]');
    if (!menu) return ['there is no menu'];
    const m = menu.getBoundingClientRect();
    const b = menu.parentElement.querySelector('button').getBoundingClientRect();
    const round = (r) => [r.left, r.top, r.right, r.bottom].map(Math.round).join(' ');
    if (m.left < 0 || m.top < 0 || m.right > innerWidth + 0.5 || m.bottom > innerHeight + 0.5) bad.push(`off the window: ${round(m)}`);
    const seen = (x, y) => menu.contains(document.elementFromPoint(x, y));
    for (const x of [0.03, 0.5, 0.97]) for (const y of [0.04, 0.5, 0.96]) if (!seen(m.left + m.width * x, m.top + m.height * y)) bad.push(`covered or cut at ${x} ${y}`);
    if (all) {
      for (const el of menu.querySelectorAll('button, a')) {
        const r = el.getBoundingClientRect();
        if (!el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2))) bad.push(`"${el.textContent.trim()}" cannot be pressed`);
      }
    }
    // Under the button, above it, or next to it.
    const gaps = { under: m.top - b.bottom, above: b.top - m.bottom, next: m.left - b.right };
    if (!Object.values(gaps).some((g) => g >= 0 && g <= 20)) bad.push(`away from its button: ${round(m)}, button ${round(b)}`);
    for (const el of document.querySelectorAll('.table-wrap')) if (el.scrollHeight > el.clientHeight + 1) bad.push(`the table scrolls by ${el.scrollHeight - el.clientHeight}px`);
    if (document.documentElement.scrollWidth > innerWidth) bad.push('the page is too wide');
    return [...new Set(bad)];
  }, all);
const side = (page) => page.evaluate(() => { const m = document.querySelector('[role="menu"]'); return m.getBoundingClientRect().top < m.parentElement.getBoundingClientRect().top ? 'above' : 'under'; });
const shot = (page, name) => page.screenshot({ path: `${OUT}/menu-${name}.png` });
const guard = async (name, fn) => {
  try {
    await fn();
  } catch (e) {
    check(`${name}: ran to the end`, false, String(e.message || e).slice(0, 400));
  }
};

try {
  // The menus in lists: from the first and the last row, on every screen.
  const LISTS = { backups: /^Actions for Backup/, files: /^Actions for /, players: /^Actions for / };
  for (const [list, label] of Object.entries(LISTS))
    for (const size of Object.keys(SIZES))
      await guard(`${list}, ${size}`, async () => {
        const { page } = await open(size, `${SERVER}/${list}`);
        const buttons = page.getByRole('button', { name: label });
        await buttons.first().waitFor();
        for (const [which, button] of [['first', buttons.first()], ['last', buttons.last()]]) {
          const name = `${list}, ${size}, ${which} row`;
          await button.scrollIntoViewIfNeeded();
          await button.click();
          await page.waitForSelector(MENU);
          await settle(page);
          const bad = await wrong(page);
          check(`${name}: all of the menu shows (${await side(page)})`, !bad.length, bad);
          await shot(page, `${list}-${size}-${which}`);
          await button.click();
          check(`${name}: the button closes it`, await gone(page));
        }
        await page.context().close();
      });

  // Closing, and following its button.
  for (const size of ['wide', 'low', 'phone'])
    await guard(`closing, ${size}`, async () => {
      const { page } = await open(size, `${SERVER}/files`);
      const button = page.getByRole('button', { name: /^Actions for / }).first();
      const show = async () => (await button.click(), await page.waitForSelector(MENU), await settle(page));
      await show();
      await page.keyboard.press('Escape');
      check(`${size}: Escape closes it`, await gone(page));
      await show();
      await page.mouse.click(5, SIZES[size].viewport.height - 5);
      check(`${size}: a press outside closes it`, await gone(page));
      await show();
      const second = page.getByRole('button', { name: /^Actions for / }).nth(1);
      await second.evaluate((el) => (el.dispatchEvent(new MouseEvent('mousedown', { bubbles: true })), el.click()));
      await settle(page);
      check(`${size}: another button closes it and opens its own`, (await page.locator(MENU).count()) === 1);
      await page.keyboard.press('Escape');
      await gone(page);
      // A page long enough to scroll, whatever the screen.
      await page.evaluate(() => { document.body.style.minHeight = '3000px'; });
      await show();
      const before = await page.locator(MENU).boundingBox();
      await page.evaluate(() => scrollTo(0, 40));
      await page.waitForTimeout(150);
      const bad = await wrong(page);
      const after = await page.locator(MENU).boundingBox();
      check(`${size}: it follows its button when the page scrolls`, !bad.length && before.y !== after.y, [bad, before, after]);
      await page.evaluate(() => scrollTo(0, 2000));
      check(`${size}: it closes when its button is gone from the window`, await gone(page));
      await page.context().close();
    });

  // What the rows do, from the last row, where the menu used to be cut.
  for (const size of ['wide', 'phone'])
    await guard(`rows, ${size}`, async () => {
      const { page, calls } = await open(size, `${SERVER}/backups`);
      const button = page.getByRole('button', { name: 'Actions for Backup 5' });
      const pick = async (row, b = button) => {
        await b.click();
        await page.locator(MENU).getByRole('button', { name: row }).click();
        check(`${size}, ${row}: the menu closes`, await gone(page));
      };
      for (const row of ['Restore', 'Delete']) {
        await pick(row);
        check(`${size}, ${row}: asks first`, await page.getByRole('dialog').filter({ hasText: 'Backup 5' }).waitFor({ timeout: 3000 }).then(() => true, () => false));
        await settle(page);
        await page.keyboard.press('Escape');
        await page.waitForSelector('[role="dialog"]', { state: 'detached' });
      }
      await pick('Lock');
      await page.getByLabel('Locked').waitFor({ timeout: 3000 });
      check(`${size}: Lock locks it`, calls.includes('POST backups/b4/lock'), calls);
      await button.click();
      const rows = await page.locator(MENU).getByRole('button').allInnerTexts();
      check(`${size}: a locked one can be unlocked, not deleted`, rows.join() === 'Download,Restore,Unlock', rows);
      await page.keyboard.press('Escape');
      await pick('Download');
      await page.waitForURL('**/#downloaded', { timeout: 3000 });
      check(`${size}: Download downloads it`, calls.includes('GET backups/b4/download'), calls);
      await page.context().close();

      const files = await open(size, `${SERVER}/files`);
      const last = files.page.getByRole('button', { name: /^Actions for / }).last();
      await last.click();
      await files.page.locator(MENU).getByRole('button', { name: 'Copy' }).click();
      await files.page.getByText('was copied.').waitFor({ timeout: 3000 });
      check(`${size}: Copy copies the file, and doesn't open it`, files.calls.includes('POST files/copy') && files.page.url().endsWith('/files'), [files.calls, files.page.url()]);
      await last.click();
      await files.page.locator(MENU).getByRole('button', { name: 'Rename or move' }).click();
      await files.page.getByRole('dialog').waitFor({ timeout: 3000 });
      check(`${size}: Rename opens its dialog`, true);
      await settle(files.page);
      await files.page.keyboard.press('Escape');
      await files.page.waitForSelector('[role="dialog"]', { state: 'detached' });
      await files.page.getByRole('button', { name: 'New', exact: true }).click();
      await settle(files.page);
      const bad = await wrong(files.page);
      check(`${size}: New shows whole`, !bad.length, bad);
      await files.page.locator(MENU).getByRole('button', { name: 'Folder' }).click();
      await files.page.getByRole('dialog').waitFor({ timeout: 3000 });
      check(`${size}: New, Folder opens its dialog`, true);
      await files.page.context().close();

      const players = await open(size, `${SERVER}/players`);
      await players.page.getByRole('button', { name: 'Actions for Notch' }).click();
      await players.page.locator(MENU).getByRole('button', { name: 'Make operator' }).click();
      check(`${size}: Make operator is sent`, await players.page.waitForRequest((r) => r.method() === 'POST' && r.url().endsWith('/players'), { timeout: 100 }).then(() => true, () => players.calls.includes('POST players')), players.calls);
      await players.page.context().close();
    });

  // The top bar in every layout, and with the assistant open.
  for (const nav of ['bar', 'floating', 'islands', 'centered', 'rail'])
    for (const size of nav === 'bar' ? Object.keys(SIZES) : ['wide', 'low'])
      await guard(`${nav}, ${size}`, async () => {
        const { page } = await open(size, `${SERVER}/backups`, { nav });
        const bar = page.locator('.topbar');
        for (const [name, button] of [['servers', bar.locator('.switcher')], ['activity', bar.getByRole('button', { name: /^Recent activity/ })], ['account', bar.getByRole('button', { name: 'Account menu' })]]) {
          if (name === 'servers' && nav === 'centered') continue;
          await button.click();
          await page.waitForSelector(MENU);
          await page.waitForSelector('.menu .skeleton', { state: 'detached' });
          await settle(page);
          const bad = await wrong(page, name === 'account' && size !== 'low');
          check(`${nav}, ${size}: ${name} shows`, !bad.length, bad);
          if (nav === 'rail') check(`${nav}, ${size}: ${name} is next to the bar`, await page.evaluate(() => document.querySelector('[role="menu"]').getBoundingClientRect().left >= 60));
          await shot(page, `${nav}-${size}-${name}`);
          if (name === 'servers') {
            await page.getByPlaceholder('Find a server').fill('no such server');
            await page.getByText('No servers match.').waitFor({ timeout: 2000 });
            await settle(page);
            const short = await wrong(page, false);
            check(`${nav}, ${size}: servers stays in place while searching`, !short.length, short);
          }
          await page.keyboard.press('Escape');
          check(`${nav}, ${size}: ${name} closes`, await gone(page));
        }
        await page.context().close();
      });
  for (const size of Object.keys(SIZES))
    await guard(`chats, ${size}`, async () => {
      const { page, calls } = await open(size, `${SERVER}/backups`);
      await page.locator('.topbar').getByRole('button', { name: 'Assistant' }).click();
      await page.waitForSelector('.ai-composer');
      await page.waitForTimeout(350);
      await page.getByRole('button', { name: 'Earlier chats' }).click();
      await page.getByText(CHAT).waitFor();
      await settle(page);
      const bad = await wrong(page, false);
      check(`chats, ${size}: shows`, !bad.length, bad);
      await shot(page, `chats-${size}`);
      await page.getByRole('button', { name: `Delete ${CHAT}` }).click();
      await page.getByText(CHAT).waitFor({ state: 'detached', timeout: 3000 });
      check(`chats, ${size}: one can be deleted, and the list stays open`, calls.includes('DELETE chats/k0') && (await page.locator(MENU).count()) === 1, calls);
      await page.keyboard.press('Escape');
      check(`chats, ${size}: Escape closes the list, not the assistant`, (await gone(page)) && (await page.locator('.ai-composer').count()) === 1);
      await page.context().close();
    });

  // The address on the console page: one line at any width, and the port always shows.
  await guard('address', async () => {
    const { page } = await open('wide', `${SERVER}/backups`);
    await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
    for (const host of ['v9.dsh.fra.123456789.xyz', 'node-one.fra.123456789.xyz', 'a-very-long-name.for-a-node.frankfurt.example-hosting.example.com']) {
      const long = host.length > 40;
      await page.route(/\/api\/client\/servers\/1a7ce997(\?|$)/, async (r) => {
        const json = await (await r.fetch()).json();
        for (const a of json.attributes.relationships.allocations.data) a.attributes.ip_alias = host;
        await r.fulfill({ json });
      });
      await page.goto(SERVER);
      for (const width of [1920, 1440, 1101, 1100, 900, 800, 641, 640, 480, 430, 412, 390, 360, 320]) {
        await page.setViewportSize({ width, height: 900 });
        await page.locator('.stat-address').waitFor();
        await settle(page);
        const got = await page.evaluate(() => {
          const box = document.querySelector('.stat-address');
          const [name, port] = box.querySelectorAll('.copy-text > span');
          const [b, n, p, i, l] = [box, name, port, box.querySelector('svg'), box.closest('.stat-row').querySelector('.stat-label')].map((el) => el.getBoundingClientRect());
          return { one: Math.abs(n.top - p.top) < 1 && b.height < 30, inside: p.right <= b.right + 0.5, whole: name.scrollWidth <= name.clientWidth, icon: i.top >= l.top - 2 && i.bottom <= n.top + 2, port: port.textContent, box: b.width, font: getComputedStyle(port).fontSize };
        });
        console.log(`     ${host.length} characters at ${width}: ${got.font} in ${got.box}`);
        check(`address, ${width} wide, ${host.length} characters: one line with the port`, got.one && got.inside && got.icon && /^:\d+$/.test(got.port) && (long || width < 360 || got.whole), got);
        if ([1440, 800, 390].includes(width)) await shot(page, `address-${width}-${host.length}`);
      }
      await page.locator('.stat-address .copy-text').click();
      const copied = await page.evaluate(() => navigator.clipboard.readText());
      check(`address, ${host.length} characters: a press copies all of it`, copied === `${host}:25565`, copied);
    }
    await page.context().close();
  });
} finally {
  await browser.close();
  mock.kill();
}
console.log(`\n${failed} failed, pictures in ${OUT}`);
process.exit(failed ? 1 : 0);
