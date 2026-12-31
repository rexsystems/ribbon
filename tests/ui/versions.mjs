// The Version page of a proxy in a real Chrome, against web/dev/mock-server.mjs: Velocity,
// BungeeCord and Lilac to pick from, what a switch changes, and who may do it. Pictures go to $OUT.
//
//     cd web && npm ci && npm run build && npm i --no-save playwright-core && node ../tests/ui/versions.mjs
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
const PORT = 8501;
const URL_ = `http://127.0.0.1:${PORT}`;
const mock = spawn(process.execPath, ['dev/mock-server.mjs'], { cwd: web, env: { ...process.env, MOCK_DIST: '1', MOCK_PORT: String(PORT), MOCK_AUTOLOGIN: '1', MOCK_SERVERS: '4' }, stdio: ['ignore', 'ignore', 'inherit'] });
for (let i = 0; !(await fetch(URL_).then((r) => r.ok, () => false)); i++) {
  if (i > 50) throw new Error('the mock panel did not start');
  await new Promise((r) => setTimeout(r, 200));
}
const browser = await chromium.launch({ channel: 'chrome' });
const SIZES = { wide: { viewport: { width: 1440, height: 1100 } }, phone: { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true } };
const JAVA = 'java -Xms128M -Xmx{{SERVER_MEMORY}}M -XX:+UseG1GC -XX:G1HeapRegionSize=4M -jar {{SERVER_JARFILE}}';
const LILAC = './lilac --config lilac.yml --data data --bind 0.0.0.0:{{SERVER_PORT}}';

async function open(size, admin = true) {
  const ctx = await browser.newContext(SIZES[size]);
  const sent = [];
  await ctx.route(/\/api\/client\/servers\/1a7ce997(\?|$)/, async (r) => {
    const json = await (await r.fetch()).json();
    await r.fulfill({ json: { ...json, meta: { ...json.meta, extensions: [{ id: 'versions', label: 'Version' }] } } });
  });
  // No console here, so the page can't know whether the server runs; the panel checks that too.
  await ctx.route('**/servers/1a7ce997/websocket', (r) => r.fulfill({ status: 502, json: { errors: [] } }));
  await ctx.route('**/extensions/job', (r) => r.fulfill({ json: { job: null } }));
  await ctx.route(/\/extensions\/versions(\/.*)?$/, (r) => {
    const [, software, version] = new URL(r.request().url()).pathname.match(/\/versions(?:\/([^/]+))?(?:\/([^/]+))?$/);
    if (r.request().method() === 'POST') {
      sent.push(r.request().postDataJSON());
      return r.fulfill({ json: { job: { id: 'j', kind: 'version', title: 'Lilac 0.1.0', status: 'running', step: 'Downloading', done: 0, total: 1, error: null, notes: [], cancellable: false } } });
    }
    if (!software) {
      const other = { changes_egg: true, locked: !admin };
      return r.fulfill({ json: { current: { id: 'velocity', software: 'Velocity', version: '4.4.1', build: '7', jar: 'velocity.jar', java: 25, proxy: true }, software: [
        { id: 'velocity', name: 'Velocity', description: 'The modern proxy for connecting several servers. A good default.' },
        { id: 'bungeecord', name: 'BungeeCord', description: 'The classic proxy, for networks that need BungeeCord plugins.', ...other },
        { id: 'lilac', name: 'Lilac', description: 'A light proxy written in Rust, with antibot, AntiVPN and a firewall built in.', ...other },
      ] } });
    }
    if (!version) return r.fulfill({ json: { data: (software === 'velocity' ? ['4.4.1', '4.4.0'] : software === 'lilac' ? ['0.1.0'] : ['2122', '2121']).map((id) => ({ id, stable: true })) } });
    const java = { minimum: null, current: 25, fits: true, switch_to: null, can_switch: false };
    if (software === 'velocity') return r.fulfill({ json: { builds: [{ id: '7', channel: 'stable' }], java } });
    const lilac = software === 'lilac';
    return r.fulfill({ json: { builds: [], java, switch: {
      allowed: admin, adds_egg: lilac, egg: { from: 'Velocity', to: lilac ? 'Lilac' : 'Bungeecord' }, startup: { from: JAVA, to: lilac ? LILAC : JAVA },
      image: { from: 'ghcr.io/pelican-eggs/yolks:java_25', to: lilac ? 'ghcr.io/pelican-eggs/yolks:debian' : 'ghcr.io/pterodactyl/yolks:java_25' }, file: lilac ? 'lilac' : 'bungeecord.jar',
    } } });
  });
  const page = await ctx.newPage();
  page.on('pageerror', (e) => check(`${size}: no errors on the page`, false, String(e)));
  await page.goto(`${URL_}/server/1a7ce997/versions`);
  await page.getByRole('radio').first().waitFor();
  return { page, sent };
}
const text = (page) => page.evaluate(() => document.body.innerText);
const fits = (page) => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth);

try {
  for (const size of Object.keys(SIZES)) {
    const { page, sent } = await open(size);
    check(`${size}: three proxies to pick from`, (await page.getByRole('radio').count()) === 3);
    check(`${size}: its own proxy changes nothing else`, !(await text(page)).includes('Startup command'));
    await page.getByRole('radio', { name: /^BungeeCord/ }).click();
    await page.getByRole('button', { name: 'Install BungeeCord 2122' }).waitFor();
    check(`${size}: BungeeCord has builds and no second list`, (await text(page)).includes('BungeeCord build') && !(await text(page)).includes('Loader'));
    await page.getByRole('radio', { name: /^Lilac/ }).click();
    const button = page.getByRole('button', { name: 'Install Lilac 0.1.0' });
    await button.waitFor();
    await page.getByText('Going to Lilac also changes').waitFor();
    const t = await text(page);
    check(`${size}: the page says what a switch changes`, [LILAC, JAVA, 'yolks:debian', 'egg library'].every((x) => t.includes(x)), t);
    check(`${size}: nothing sticks out`, await fits(page));
    await page.screenshot({ path: `${OUT}/versions-${size}.png`, fullPage: true });
    await button.click();
    const dialog = page.getByRole('dialog');
    await dialog.getByText('All your files stay').waitFor();
    check(`${size}: the question names no worlds`, !(await dialog.innerText()).includes('world'), await dialog.innerText());
    await page.waitForTimeout(300);
    await page.screenshot({ path: `${OUT}/versions-${size}-confirm.png` });
    await dialog.getByRole('button', { name: 'Install' }).click();
    await page.getByText('Downloading').waitFor();
    check(`${size}: sends the switch`, sent.length === 1 && sent[0].software === 'lilac' && sent[0].version === '0.1.0' && sent[0].switch_java === false, sent);
    await page.context().close();
  }
  const { page } = await open('wide', false);
  check('not an admin: the other proxies are locked and say why', (await page.getByRole('radio', { name: /^Lilac/ }).isDisabled()) && (await text(page)).includes('Only an administrator can switch to it.'));
  check('not an admin: Velocity still installs', await page.getByRole('button', { name: 'Install Velocity 4.4.1' }).isEnabled());
  await page.screenshot({ path: `${OUT}/versions-locked.png`, fullPage: true });
} catch (e) {
  check('ran to the end', false, String(e.stack || e).slice(0, 900));
} finally {
  await browser.close();
  mock.kill();
}
console.log(failed ? `${failed} failed` : 'all passed');
process.exit(failed ? 1 : 0);
