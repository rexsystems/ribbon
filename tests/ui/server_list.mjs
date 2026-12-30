// The server list in a real Chrome, against web/dev/mock-server.mjs: every look with one, a few
// and many servers, on a computer and a phone, dark and light; and arranging with the mouse,
// a finger and the keyboard; and picking the look in the theme studio. Pictures go to $OUT (default /tmp/ribbon-ui).
//
//     cd web && npm ci && npm run build && npm i --no-save playwright-core && node ../tests/ui/server_list.mjs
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
const kids = [];
const up = async (url) => {
  for (let i = 0; i < 50; i++) {
    if (await fetch(url).then((r) => r.ok, () => false)) return url;
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`${url} did not start`);
};
let port = 8200;
async function panel(servers, groups) {
  const at = port++;
  kids.push(spawn(process.execPath, ['dev/mock-server.mjs'], { cwd: web, env: { ...process.env, MOCK_DIST: '1', MOCK_PORT: String(at), MOCK_AUTOLOGIN: '1', MOCK_SERVERS: String(servers), ...(groups ? { MOCK_GROUPS: '1' } : {}) }, stdio: ['ignore', 'ignore', 'inherit'] }));
  return up(`http://127.0.0.1:${at}/`);
}

const browser = await chromium.launch({ channel: 'chrome' });
const SIZES = { pc: { viewport: { width: 1440, height: 900 } }, laptop: { viewport: { width: 1100, height: 800 } }, phone: { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true } };
async function open(url, size, { theme = 'dark', view, look } = {}) {
  const ctx = await browser.newContext(SIZES[size]);
  await ctx.addInitScript((t) => localStorage.setItem('rx-theme', t), theme);
  if (view) look = { ...look, servers: view };
  if (look) await ctx.route('**/api/ribbon/config', (r) => r.fulfill({ json: { name: 'Ribbon', locale: 'en', version: '0.1.0', recaptcha: { enabled: false, site_key: '' }, look } }));
  const page = await ctx.newPage();
  page.on('pageerror', (e) => check('no errors on the page', false, String(e)));
  await page.goto(url);
  await page.waitForSelector(':is(.sv-card .sv-fact, .sv-row .sv-fact, .sv-detail .sv-fact, .srv-line .badge):visible');
  await page.waitForTimeout(500);
  return page;
}
const shot = (page, name, fullPage = false) => page.screenshot({ path: `${OUT}/${name}.png`, fullPage });
/** Nothing wider than the screen, and nothing sticking out of its card or row. */
const layout = (page) =>
  page.evaluate(() => {
    const bad = [];
    if (document.documentElement.scrollWidth > innerWidth) bad.push(`page ${document.documentElement.scrollWidth} > ${innerWidth}`);
    for (const box of document.querySelectorAll('.sv-card, .sv-row, .sv-pick, .sv-detail, .srv-line, .sv-sum-cell, .srv-bar, .arr-row, .arr-head, .arr-bar')) {
      const b = box.getBoundingClientRect();
      for (const el of box.querySelectorAll('*')) {
        const r = el.getBoundingClientRect();
        if (r.width && (r.right > b.right + 1 || r.left < b.left - 1 || r.bottom > b.bottom + 4)) {
          bad.push(`${box.className} > ${el.className?.baseVal ?? el.className} ${Math.round(r.left - b.left)}..${Math.round(r.right - b.left)} of ${Math.round(b.width)}, ${Math.round(r.bottom - b.bottom)} below`);
          break;
        }
      }
    }
    return [...new Set(bad)].slice(0, 6);
  });

/** What a picture would tell: how things sit, texts that run into each other or are cut off, and hard to read colors. */
const describe = (page) =>
  page.evaluate(() => {
    const out = { boxes: {}, overlaps: [], cut: [], faint: [] };
    const seen = (el) => el.getClientRects().length && getComputedStyle(el).visibility !== 'hidden';
    const size = (el) => { const r = el.getBoundingClientRect(); return [r.left, r.top + scrollY, r.width, r.height].map(Math.round).join(' '); };
    for (const sel of ['.page-head', '.page-head .search-input', '.sv-sum', '.sv-sum-cell', '.srv-bar', '.srv-group-head', '.sv-card', '.sv-row', '.sv-pick', '.sv-side', '.sv-detail', '.srv-line', '.sv-tile', '.sv-plot', '.sv-idle', '.sv-facts', '.sv-fact', '.arr-group', '.arr-head', '.arr-row', '.arr-grip', '.arr-bar']) {
      const all = [...document.querySelectorAll(sel)].filter(seen);
      if (all.length) out.boxes[sel] = `${all.length}: ${all.slice(0, 5).map(size).join(' | ')}`;
    }
    const main = document.querySelector('.container') ?? document.querySelector('.content');
    const texts = [...main.querySelectorAll('*')].filter((el) => seen(el) && !el.closest('.sr-only, [aria-hidden=true], .studio-bar') && [...el.childNodes].some((n) => n.nodeType === 3 && n.data.trim()));
    const name = (el) => `${(el.textContent || '').trim().slice(0, 30)} (${el.className})`;
    const rects = texts.map((el) => { const range = document.createRange(); range.selectNodeContents(el); const r = range.getBoundingClientRect(); const c = el.closest('.truncate')?.getBoundingClientRect(); return { el, l: r.left, r: Math.min(r.right, c?.right ?? 1e9), t: r.top, b: r.bottom }; }).slice(0, 400);
    for (let i = 0; i < rects.length; i++)
      for (let j = i + 1; j < rects.length; j++) {
        const [a, b] = [rects[i], rects[j]];
        if (a.el.contains(b.el) || b.el.contains(a.el)) continue;
        if (Math.min(a.r, b.r) - Math.max(a.l, b.l) > 2 && Math.min(a.b, b.b) - Math.max(a.t, b.t) > 5) out.overlaps.push(`${name(a.el)} x ${name(b.el)}`);
      }
    for (const el of main.querySelectorAll('.truncate, .select-value')) if (seen(el) && el.scrollWidth > el.clientWidth + 1) out.cut.push(name(el));
    const canvas = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
    const rgba = (c) => { canvas.clearRect(0, 0, 1, 1); canvas.fillStyle = c; canvas.fillRect(0, 0, 1, 1); return [...canvas.getImageData(0, 0, 1, 1).data]; };
    const lum = (c) => c.slice(0, 3).map((v) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)).reduce((n, v, i) => n + v * [0.2126, 0.7152, 0.0722][i], 0);
    const worst = {};
    for (const el of texts) {
      let bg = null;
      for (let p = el; p && !bg; p = p.parentElement) { const c = rgba(getComputedStyle(p).backgroundColor); if (c[3] > 200) bg = c; }
      const [x, y] = [lum(rgba(getComputedStyle(el).color)), lum(bg || [11, 12, 15])];
      const ratio = (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
      const k = String(el.className);
      if (ratio < 3 && (!worst[k] || ratio < worst[k])) worst[k] = Math.round(ratio * 10) / 10;
    }
    out.faint = worst;
    out.overlaps = [...new Set(out.overlaps)].slice(0, 8);
    out.cut = [...new Set(out.cut)].slice(0, 12);
    out.height = document.documentElement.scrollHeight;
    return out;
  });

try {
  const [one, three, many] = await Promise.all([panel(1), panel(3, true), panel(60, true)]);
  const CUSTOM = { accent: '#7c6cf2', hue: 255, tint: 45, nav: 'floating', fill: 'glow', c1: '#7c6cf2', c2: '#2aa7a0', strength: 45, panels: 70, radius: 14, density: 'roomy', fontSize: 16 };
  const looks = [
    ['one-pc', one, 'pc'], ['one-phone', one, 'phone'], ['three-pc', three, 'pc'], ['three-phone', three, 'phone', {}, true], ['three-light-pc', three, 'pc', { theme: 'light' }],
    ['many-pc', many, 'pc', {}, true], ['many-laptop', many, 'laptop'], ['many-phone', many, 'phone'], ['many-light-phone', many, 'phone', { theme: 'light' }],
    ...['rows', 'details'].flatMap((view) => [
      [`${view}-one-pc`, one, 'pc', { view }], [`${view}-one-phone`, one, 'phone', { view }, true], [`${view}-three-pc`, three, 'pc', { view }], [`${view}-three-light-pc`, three, 'pc', { view, theme: 'light' }], [`${view}-three-phone`, three, 'phone', { view }, true],
      [`${view}-pc`, many, 'pc', { view }, true], [`${view}-laptop`, many, 'laptop', { view }], [`${view}-phone`, many, 'phone', { view }], [`${view}-theme-pc`, three, 'pc', { view, look: CUSTOM }],
    ]),
    ['compact-pc', many, 'pc', { view: 'compact' }], ['compact-phone', many, 'phone', { view: 'compact' }],
    ['theme-pc', three, 'pc', { look: CUSTOM }],
  ];
  const check1 = async ([name, url, size, opts, full]) => {
    const page = await open(url, size, opts);
    const bad = await layout(page);
    check(`${name}: everything fits`, !bad.length, bad);
    const d = await describe(page);
    check(`${name}: no text runs into another`, !d.overlaps.length, d.overlaps);
    console.log(`INFO ${name} ${JSON.stringify(d)}`);
    const uneven = await page.evaluate(() => {
      const rows = {};
      for (const c of document.querySelectorAll('.sv-card')) (rows[Math.round(c.getBoundingClientRect().top)] ??= []).push(Math.round(c.querySelector('.sv-facts').getBoundingClientRect().top));
      return Object.values(rows).filter((tops) => Math.max(...tops) - Math.min(...tops) > 1);
    });
    check(`${name}: cards next to each other line up`, !uneven.length, uneven.slice(0, 3));
    await shot(page, name, full);
    await page.context().close();
  };
  // A few at a time: all at once would be too much for a small runner.
  const queue = [...looks];
  await Promise.all(Array.from({ length: 6 }, async () => { while (queue.length) await check1(queue.shift()); }));

  // The list with details, and its place on a phone.
  const det = await open(three, 'pc', { view: 'details' });
  const about = (page, box) => page.locator(`${box} h2`).textContent();
  check('details: the first server is open', (await about(det, '.sv-side')) === (await det.locator('.sv-pick .srv-name').first().textContent()));
  const second = await det.locator('.sv-pick .srv-name').nth(1).textContent();
  await det.locator('.sv-pick').nth(1).focus();
  await det.keyboard.press('Enter');
  check('details: another one opens with the keyboard', (await about(det, '.sv-side')) === second && (await det.locator('.sv-inline').isVisible()) === false, await about(det, '.sv-side'));
  await det.locator('.sv-side .btn.primary').click();
  check('details: Open goes to the server', /\/server\/\w+/.test(det.url()), det.url());
  await det.goBack();
  await det.waitForSelector('.sv-side h2');
  check('details: coming back shows the same one', (await about(det, '.sv-side')) === second, await about(det, '.sv-side'));
  await det.context().close();
  const small = await open(three, 'phone', { view: 'details' });
  await small.locator('.sv-pick').nth(1).tap();
  const [rowBox, inline] = [await small.locator('.sv-pick').nth(1).boundingBox(), await small.locator('.sv-inline').boundingBox()];
  check('details on a phone: they open under the row', (await small.locator('.sv-side').isVisible()) === false && Math.abs(inline.y - rowBox.y - rowBox.height) < 2 && inline.width > 340, [rowBox, inline]);
  await small.context().close();

  // Only the theme studio changes the look, for everyone.
  const own = await panel(3);
  const admin = await open(own, 'pc');
  check('no look to pick on the page itself', (await admin.locator('.srv-views, .page-head [role=radiogroup]').count()) === 0);
  await admin.goto(`${own}admin/theme`);
  await admin.click('.studio-tabs >> text=Server list');
  for (const [label, sel] of [['Full rows', '.sv-row'], ['Compact', '.srv-line'], ['Wide cards', '.sv-card'], ['List with details', '.sv-side']]) {
    await admin.getByRole('radio', { name: label }).click();
    check(`studio: ${label} shows in the preview`, await admin.locator(`.studio-preview ${sel}`).first().isVisible());
    const bad = await layout(admin);
    check(`studio: ${label} fits`, !bad.length, bad);
    const d = await describe(admin);
    check(`studio: ${label}, no text runs into another`, !d.overlaps.length, d.overlaps);
    console.log(`INFO studio-${label} ${JSON.stringify(d)}`);
    await shot(admin, `studio-${label.replace(/ /g, '-').toLowerCase()}`);
  }
  const [opts, prev] = [await admin.locator('.studio-panel').boundingBox(), await admin.locator('.studio-preview').boundingBox()];
  check('studio: the preview is right under the choice', prev.y - opts.y - opts.height < 30, [opts, prev]);
  await admin.locator('.studio-preview .sv-pick').nth(2).click();
  check('studio: the preview works', (await about(admin, '.studio-preview .sv-side')) === 'Discord bot');
  await admin.locator('.studio-preview .sv-side .btn.primary').click();
  check('studio: but does not leave the studio', admin.url().endsWith('/admin/theme'), admin.url());
  const other = await open(own, 'phone');
  check('others keep the old look until it is published', (await other.locator('.sv-card').count()) === 3);
  await admin.getByRole('button', { name: 'Publish' }).click();
  await admin.waitForSelector('.studio-bar', { state: 'detached' });
  await other.reload();
  await other.waitForSelector('.sv-pick');
  check('published: everyone sees it', (await other.locator('.sv-pick').count()) === 3);
  await admin.goto(`${own}admin/theme`);
  await admin.click('.studio-tabs >> text=Presets');
  await admin.click('.presets >> text=Midnight');
  await admin.click('.studio-tabs >> text=Server list');
  await admin.setViewportSize({ width: 390, height: 844 });
  check('studio on a phone: everything fits', !(await layout(admin)).length, await layout(admin));
  check('a preset leaves it alone', (await admin.getByRole('radio', { name: 'List with details' }).getAttribute('aria-checked')) === 'true');
  await Promise.all([admin.context().close(), other.context().close()]);

  // Arranging, on a panel of its own.
  const url = await panel(12);
  const names = (page, sel) => page.$$eval(sel, (els) => els.map((e) => e.textContent));
  const groups = (page) => page.$$eval('.arr-group', (gs) => gs.map((g) => [g.querySelector('.arr-name')?.value ?? g.querySelector('.arr-name')?.textContent ?? '', ...[...g.querySelectorAll('.arr-row .srv-name')].map((n) => n.textContent)]));
  const pc = await open(url, 'pc');
  await pc.click('text=Arrange');
  await pc.waitForSelector('.arr-row');
  const mid = async (page, sel) => {
    const b = await page.locator(sel).first().boundingBox();
    return [b.x + b.width / 2, b.y + b.height / 2, b];
  };
  const row = (n) => `.arr-row:has-text("${n}")`;
  let [x, y] = await mid(pc, row('Creative'));
  await pc.mouse.move(x, y);
  await pc.mouse.down();
  await pc.mouse.move(x, y - 20, { steps: 3 });
  const [, top, box] = await mid(pc, row('Survival'));
  await pc.mouse.move(x, top - box.height / 4, { steps: 4 });
  await pc.waitForTimeout(80);
  check('a line shows where it goes', await pc.locator('.arr-line').isVisible());
  await shot(pc, 'drag-pc');
  await pc.mouse.up();
  check('dragged with the mouse', (await groups(pc))[0].slice(1, 3).join() === 'Creative,Survival', (await groups(pc))[0].slice(0, 4));
  check('and not picked by that', (await pc.locator('.arr-row.picked').count()) === 0);
  await pc.click('text=New group');
  await pc.keyboard.type('Bots');
  await pc.keyboard.press('Enter');
  for (const n of ['Discord bot 1', 'Player data 1', 'Discord bot 2']) if (await pc.locator(row(n)).count()) await pc.click(`${row(n)} .srv-name`);
  await shot(pc, 'picked-pc');
  console.log(`INFO picked-pc ${JSON.stringify(await describe(pc))}`);
  check('arranging: everything fits', !(await layout(pc)).length, await layout(pc));
  await pc.getByLabel('Move to a group').click();
  await pc.getByRole('option', { name: 'Bots' }).click();
  const bots = (await groups(pc)).find((g) => g[0] === 'Bots');
  check('picked ones go to a group together', bots?.length >= 2, await groups(pc));
  await pc.locator('.arr-grip').first().focus();
  await pc.keyboard.press('ArrowDown');
  check('a group moves with the keyboard', (await groups(pc)).at(-1)[0] === 'Bots', await groups(pc));
  await pc.waitForTimeout(300);

  // The same account on a phone sees it, and drags with a finger.
  const phone = await open(url, 'phone');
  check('the phone shows the same groups', (await names(phone, '.srv-group-name')).join() === 'Other servers,Bots', await names(phone, '.srv-group-name'));
  await phone.tap('text=Arrange');
  await phone.waitForSelector('.arr-row');
  check('arranging on a phone: everything fits', !(await layout(phone)).length, await layout(phone));
  const cdp = await phone.context().newCDPSession(phone);
  const touch = (type, tx, ty) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x: tx, y: ty }] });
  const before = await groups(phone);
  const moving = before[0].at(2);
  [x, y] = await mid(phone, `${row(moving)} .arr-grip`);
  const [, to, tb] = await mid(phone, row(before[0].at(4)));
  await touch('touchStart', x, y);
  for (let i = 1; i <= 8; i++) await touch('touchMove', x, y + ((to + tb.height / 4 - y) * i) / 8);
  await phone.waitForTimeout(120);
  await shot(phone, 'drag-phone');
  await touch('touchEnd');
  await phone.waitForTimeout(80);
  check('dragged with a finger', (await groups(phone))[0].indexOf(moving) === 4, [before[0], (await groups(phone))[0]]);
  // On the row itself a finger scrolls.
  const was = JSON.stringify(await groups(phone));
  [x, y] = await mid(phone, `${row(moving)} .srv-name`);
  await touch('touchStart', x, y);
  for (let i = 1; i <= 8; i++) await touch('touchMove', x, y - i * 25);
  await touch('touchEnd');
  await phone.waitForTimeout(200);
  check('a finger on a row scrolls', JSON.stringify(await groups(phone)) === was && (await phone.evaluate(() => scrollY)) > 20, await phone.evaluate(() => scrollY));
  await phone.evaluate(() => scrollTo(0, 0));
  await phone.tap(`${row(moving)} .srv-name`);
  await shot(phone, 'picked-phone');
  console.log(`INFO picked-phone ${JSON.stringify(await describe(phone))}`);
  check('picking on a phone: everything fits', !(await layout(phone)).length, await layout(phone));
  await phone.tap('text=Done');
  await phone.waitForSelector('.srv-group');
  check('the list has the new order', (await names(phone, '.sv-card .srv-name'))[3] === moving, await names(phone, '.sv-card .srv-name'));

  // Sorting and closing.
  await pc.click('text=Done');
  await pc.waitForSelector('.srv-group');
  await pc.getByLabel('Sort by').click();
  await shot(pc, 'sort-pc');
  await pc.getByRole('option', { name: 'Name' }).click();
  await pc.waitForTimeout(400);
  const sorted = await names(pc, '.srv-group:first-child .srv-name');
  check('sorted by name', sorted.join() === [...sorted].sort((a, b) => a.localeCompare(b, 'en', { numeric: true })).join(), sorted);
  await pc.locator('.srv-group-head button').first().click();
  await pc.waitForTimeout(300);
  check('a closed group stays closed after a reload', (await pc.reload(), await pc.waitForSelector('.srv-group'), await pc.locator('.srv-group').first().locator('.sv-card').count()) === 0);
} catch (e) {
  check('ran to the end', false, String(e.stack || e));
} finally {
  await browser.close();
  kids.forEach((k) => k.kill());
}
console.log(`\n${failed} failed, pictures in ${OUT}`);
process.exit(failed ? 1 : 0);
