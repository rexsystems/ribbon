// Tiny in-memory stand-in for the Ribbon panel + a daemon websocket, for UI development
// and screenshots when no real backend is running. Not used in production.
//   node dev/mock-server.mjs            (listens on 127.0.0.1:8111)
//   RIBBON_API=http://127.0.0.1:8111 npm run dev
// MOCK_DIST=1 also serves the built UI from dist/, so no vite is needed.
// MOCK_SERVERS=60 makes that many servers, MOCK_GROUPS=1 starts with some of them in groups.
import http from 'node:http';
import { existsSync, readFileSync } from 'node:fs';
import { extname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { WebSocketServer } from 'ws';

const PORT = Number(process.env.MOCK_PORT || 8111);
const now = () => new Date().toISOString();
const ago = (m) => new Date(Date.now() - m * 60000).toISOString();
let loggedIn = process.env.MOCK_AUTOLOGIN === '1';

const list = (object, rows, extra = {}) => ({
  object: 'list',
  data: rows.map((attributes) => ({ object, attributes })),
  meta: { pagination: { total: rows.length, count: rows.length, per_page: 50, current_page: 1, total_pages: 1, links: {} }, ...extra },
});
const item = (object, attributes, meta) => ({ object, attributes, ...(meta ? { meta } : {}) });

const me = { id: 1, admin: true, username: 'admin', email: 'admin@example.com', first_name: 'Alex', last_name: 'Admin', language: 'en' };
const allocs = [
  { id: 1, ip: '10.0.0.5', ip_alias: 'play.example.net', port: 25565, notes: 'Main', is_default: true },
  { id: 2, ip: '10.0.0.5', ip_alias: null, port: 25566, notes: 'Voice chat', is_default: false },
];
const vars = [
  { name: 'Server Jar File', description: 'The name of the server jarfile to run the server with.', env_variable: 'SERVER_JARFILE', default_value: 'server.jar', server_value: 'server.jar', is_editable: true, rules: 'required|regex:/^([\\w\\d._-]+)(\\.jar)$/' },
  { name: 'Minecraft Version', description: 'The version of Minecraft to download. Use latest for the newest release.', env_variable: 'MINECRAFT_VERSION', default_value: 'latest', server_value: '1.21.4', is_editable: true, rules: 'nullable|string|max:20' },
  { name: 'Build Number', description: 'The build number for the Paper release.', env_variable: 'BUILD_NUMBER', default_value: 'latest', server_value: 'latest', is_editable: true, rules: 'required|string|max:20' },
  { name: 'Online Mode', description: 'Verify players with Mojang.', env_variable: 'ONLINE_MODE', default_value: 'true', server_value: 'true', is_editable: true, rules: 'required|in:true,false' },
];
const mkServer = (i, name, desc, node, mem, status = null) => ({
  server_owner: true,
  identifier: ['1a7ce997', '5f2b09d4', 'c31e8a20', '9d04b6f1'][i],
  internal_id: i + 1,
  uuid: ['1a7ce997-259b-452e-8b4e-cecc464142ca', '5f2b09d4-6a1e-4f0c-9a51-12b3c4d5e6f7', 'c31e8a20-1111-4c2d-9e8f-abcdefabcdef', '9d04b6f1-2222-4f3e-8a9b-0123456789ab'][i],
  name,
  node,
  is_node_under_maintenance: false,
  sftp_details: { ip: 'node1.example.net', port: 2022 },
  description: desc,
  limits: { memory: mem, swap: 0, disk: 20480, io: 500, cpu: 200, threads: null, oom_disabled: true },
  invocation: 'java -Xms128M -XX:MaxRAMPercentage=95.0 -jar server.jar',
  docker_image: 'ghcr.io/pterodactyl/yolks:java_21',
  egg_features: ['eula', 'java_version', 'pid_limit'],
  feature_limits: { databases: 2, allocations: 3, backups: 5 },
  status,
  is_suspended: false,
  is_installing: status === 'installing',
  is_transferring: false,
  relationships: { allocations: list('allocation', i === 0 ? allocs : [{ ...allocs[0], id: 10 + i, port: 25570 + i, ip_alias: null }]), variables: list('egg_variable', vars) },
});
const servers = [
  mkServer(0, 'Survival', 'Main survival world for friends', 'node-fra-1', 8192),
  mkServer(1, 'Creative', 'Build server', 'node-fra-1', 4096),
  mkServer(2, 'Velocity proxy', '', 'node-ams-1', 1024),
  mkServer(3, 'Modded 1.20', 'All the Mods 9', 'node-ams-1', 12288, 'installing'),
];
const KINDS = [['Skyblock', 'Paper', 6144], ['Modded', 'Fabric', 10240], ['Discord bot', 'Node.js Generic', 512], ['Player data', 'MariaDB 11', 2048], ['Rust weekly', 'Rust', 12288], ['Minigames', 'Purpur', 4096]];
for (let i = servers.length; i < Number(process.env.MOCK_SERVERS || 4); i++) {
  const [name, , mem] = KINDS[i % KINDS.length];
  const id = (0x2a000000 + i * 7919 * 4099).toString(16).slice(0, 8);
  const s = mkServer(0, `${name} ${1 + Math.floor(i / KINDS.length)}`, '', i % 3 ? 'node-fra-1' : 'node-ams-1', mem);
  servers.push({ ...s, identifier: id, internal_id: i + 1, uuid: `${id}-259b-452e-8b4e-cecc464142ca`, relationships: { allocations: list('allocation', [{ ...allocs[0], id: 100 + i, port: 25600 + i, ip_alias: null }]) } });
}
servers.length = Math.min(servers.length, Number(process.env.MOCK_SERVERS || 4));
const states = { '1a7ce997': 'running', '5f2b09d4': 'running', c31e8a20: 'offline', '9d04b6f1': 'offline' };
servers.forEach((s, i) => (states[s.identifier] ??= i % 9 === 5 ? 'offline' : 'running'));

// ---- the server list: own order, groups and what the cards show ----
const REST = { id: 'rest', name: '' };
/** Published in the theme studio; MOCK_LIST=rows starts with another look of the list. */
let look = process.env.MOCK_LIST ? { servers: process.env.MOCK_LIST } : null;
let saved = { version: 0, sort: 'mine', groups: [{ ...REST, servers: servers.map((s) => s.uuid) }] };
if (process.env.MOCK_GROUPS) {
  const of = (re) => servers.filter((s) => re.test(s.name)).map((s) => s.uuid);
  const groups = [{ id: 'net', name: 'My network', servers: of(/Survival|Creative|proxy/) }, { id: 'bots', name: 'Bots and databases', servers: of(/bot|data/) }].filter((g) => g.servers.length);
  const placed = groups.flatMap((g) => g.servers);
  saved.groups = [...groups, { ...REST, servers: saved.groups[0].servers.filter((u) => !placed.includes(u)) }];
}
const wave = (i, base, swing) => Array.from({ length: 120 }, (_, n) => Math.max(0, base + swing * (Math.sin((n + i * 17) / 9) + 0.6 * Math.sin((n * (i + 3)) / 5) + 0.3 * Math.sin(n * 1.7 + i))));
const PIXELS = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAFUlEQVR42mNUiJ7zgIGBgYmBgQEADkcBuEl7zHkAAAAASUVORK5CYII=';
function liveOf(s) {
  const i = servers.indexOf(s);
  const on = states[s.identifier] === 'running';
  const mb = 1048576;
  const game = i < 4 ? ['Paper', 'Paper', 'Velocity', 'Forge Minecraft'][i] : KINDS[i % KINDS.length][1];
  const cpu = wave(i, 30 + ((i * 37) % 90), 9 + (i % 5) * 3).map((n) => (on ? n : 0));
  const memory = wave(i + 5, s.limits.memory * mb * (0.4 + (i % 5) / 10), s.limits.memory * mb * 0.03).map((n) => (on ? Math.round(n) : 0));
  const mc = /Paper|Velocity|Fabric|Purpur/.test(game);
  return {
    state: s.status ? 'offline' : states[s.identifier], cpu: cpu.at(-1), memory: memory.at(-1), disk: (1.2 + (i % 7)) * 1e9, uptime: on ? 3.6e6 * (5 + i * 13) : 0, every: 30, history: { cpu, memory }, game,
    ...(on && mc ? { version: game === 'Velocity' ? null : '1.21.11', icon: i % 3 === 0 ? PIXELS : null, players: { online: (i * 7) % 23, max: 40, names: ['Mara', 'Jonas'] } } : {}),
    backup: i % 4 === 3 ? null : ago(200 + i * 377), next: i % 3 === 0 ? { name: 'Nightly restart', at: ago(-190 - i * 11) } : null,
    ...(on ? {} : { power: { event: 'stop', at: ago(180), by: 'mara' } }),
  };
}
function arranged(url, found) {
  const p = url.searchParams;
  const sort = p.get('arrange') === 'saved' ? saved.sort : p.get('arrange');
  const closed = (p.get('closed') || '').split(',');
  const order = saved.groups.flatMap((g) => g.servers);
  const value = new Map(Object.entries({ name: (s) => s.name, newest: (s) => -s.internal_id, running: (s) => (states[s.identifier] === 'running' ? 0 : 1), cpu: (s) => -liveOf(s).cpu, memory: (s) => -liveOf(s).memory, disk: (s) => -liveOf(s).disk })).get(sort) || (() => 0);
  const cmp = (a, b) => (typeof value(a) === 'string' ? value(a).localeCompare(value(b), 'en', { numeric: true }) : value(a) - value(b)) || order.indexOf(a.uuid) - order.indexOf(b.uuid);
  const groups = saved.groups.map((g) => ({ ...g, all: found.filter((s) => g.servers.includes(s.uuid)).sort(cmp) })).filter((g) => g.all.length);
  const shown = groups.filter((g) => !closed.includes(g.id)).flatMap((g) => g.all);
  const pages = Math.max(1, Math.ceil(shown.length / 50));
  const page = Math.min(pages, Number(p.get('page') || 1));
  const here = shown.slice((page - 1) * 50, page * 50);
  const sections = groups.map((g) => ({ id: g.id, name: g.name, total: g.all.length, servers: here.filter((s) => g.all.includes(s)).map((s) => s.uuid) })).filter((g) => g.servers.length || closed.includes(g.id));
  return { ...list('server', here), meta: { pagination: { total: shown.length, count: here.length, per_page: 50, current_page: page, total_pages: pages, links: {} }, arrangement: { sort, total: found.length, groups: saved.groups.length - 1, sections } } };
}

const files = {
  '/': [
    ['plugins', false, 0], ['world', false, 0], ['world_nether', false, 0], ['logs', false, 0], ['config', false, 0],
    ['server.jar', true, 48211234, 'application/jar'], ['server.properties', true, 1432, 'text/plain'], ['eula.txt', true, 158, 'text/plain'],
    ['bukkit.yml', true, 1121, 'text/plain'], ['spigot.yml', true, 5512, 'text/plain'], ['ops.json', true, 210, 'application/json'],
    ['whitelist.json', true, 2, 'application/json'], ['backup-2026-12-01.tar.gz', true, 812345678, 'application/gzip'],
  ],
};
const fileObjs = (dir) =>
  (files[dir] || [['README.txt', true, 64, 'text/plain']]).map(([name, isFile, size, mime], i) => ({
    name, mode: isFile ? '-rw-r--r--' : 'drwxr-xr-x', mode_bits: isFile ? '644' : '755', size, is_file: isFile, is_symlink: false,
    mimetype: isFile ? mime : 'inode/directory', created_at: ago(5000 + i), modified_at: ago(30 + i * 97),
  }));
const contents = {
  '/server.properties': `#Minecraft server properties\nenable-jmx-monitoring=false\nrcon.port=25575\nlevel-seed=\ngamemode=survival\nenable-command-block=false\nenable-query=false\nlevel-name=world\nmotd=A Ribbon Server\nquery.port=25565\npvp=true\ndifficulty=normal\nnetwork-compression-threshold=256\nmax-tick-time=60000\nrequire-resource-pack=false\nuse-native-transport=true\nmax-players=20\nonline-mode=true\nenable-status=true\nallow-flight=false\nview-distance=10\nserver-ip=0.0.0.0\nserver-port=25565\nsimulation-distance=10\nspawn-protection=16\nwhite-list=false\n`,
  '/bukkit.yml': `settings:\n  allow-end: true\n  warn-on-overload: true\n  permissions-file: permissions.yml\n  update-folder: update\n  plugin-profiling: false\n  connection-throttle: 4000\n  query-plugins: true\n  shutdown-message: Server closed\nspawn-limits:\n  monsters: 70\n  animals: 10\n  water-animals: 5\nchunk-gc:\n  period-in-ticks: 600\nticks-per:\n  animal-spawns: 400\n  monster-spawns: 1\n  autosave: 6000\n`,
};

const perms = {
  websocket: { description: 'Allows the user to connect to the server websocket.', keys: { connect: 'Allows a user to connect to the websocket instance.' } },
  control: { description: 'Permissions that control a user\'s ability to control the power state of a server.', keys: { console: 'Send commands to the server console.', start: 'Start the server.', stop: 'Stop the server.', restart: 'Restart the server.' } },
  user: { description: 'Manage other subusers on a server.', keys: { create: 'Create new subusers.', read: 'View subusers.', update: 'Modify other subusers.', delete: 'Delete subusers.' } },
  file: { description: 'Control a user\'s ability to modify the filesystem.', keys: { create: 'Create files and folders.', read: 'View folder contents.', 'read-content': 'Read and download files.', update: 'Update files and folders.', delete: 'Delete files.', archive: 'Archive and extract files.', sftp: 'Connect over SFTP.' } },
  backup: { description: 'Manage server backups.', keys: { create: 'Create backups.', read: 'View backups.', delete: 'Delete backups.', download: 'Download backups.', restore: 'Restore backups.' } },
};

const nodes = [
  { id: 1, uuid: '8f3a1c2e-0000-4a1b-9c2d-111111111111', public: true, name: 'node-fra-1', description: 'Frankfurt, Ryzen 9 7950X', location_id: 1, fqdn: 'node1.example.net', scheme: 'https', behind_proxy: false, maintenance_mode: false, memory: 65536, memory_overallocate: 0, disk: 1024000, disk_overallocate: 0, upload_size: 100, daemon_listen: 8080, daemon_sftp: 2022, daemon_base: '/var/lib/pterodactyl/volumes', created_at: ago(90000), updated_at: ago(400), allocated_resources: { memory: 12288, disk: 40960 } },
  { id: 2, uuid: '8f3a1c2e-0000-4a1b-9c2d-222222222222', public: true, name: 'node-ams-1', description: 'Amsterdam', location_id: 2, fqdn: 'node2.example.net', scheme: 'https', behind_proxy: true, maintenance_mode: false, memory: 32768, memory_overallocate: 10, disk: 512000, disk_overallocate: 0, upload_size: 100, daemon_listen: 443, daemon_sftp: 2022, daemon_base: '/var/lib/pterodactyl/volumes', created_at: ago(80000), updated_at: ago(800), allocated_resources: { memory: 13312, disk: 40960 } },
];
const locations = [
  { id: 1, short: 'de-fra', long: 'Frankfurt, Germany', created_at: ago(99999), updated_at: ago(9999) },
  { id: 2, short: 'nl-ams', long: 'Amsterdam, Netherlands', created_at: ago(99999), updated_at: ago(9999) },
];
const users = [
  { id: 1, external_id: null, uuid: 'u-1', username: 'admin', email: 'admin@example.com', first_name: 'Alex', last_name: 'Admin', language: 'en', root_admin: true, '2fa': true, created_at: ago(99999), updated_at: ago(100) },
  { id: 2, external_id: null, uuid: 'u-2', username: 'mara', email: 'mara@example.com', first_name: 'Mara', last_name: 'Lind', language: 'en', root_admin: false, '2fa': false, created_at: ago(50000), updated_at: ago(100) },
  { id: 3, external_id: 'whmcs-44', uuid: 'u-3', username: 'jonas', email: 'jonas@example.org', first_name: 'Jonas', last_name: 'Weber', language: 'en', root_admin: false, '2fa': true, created_at: ago(20000), updated_at: ago(100) },
];
const eggVars = vars.map((v, i) => ({ id: i + 1, egg_id: 1, name: v.name, description: v.description, env_variable: v.env_variable, default_value: v.default_value, user_viewable: true, user_editable: true, rules: v.rules, created_at: ago(9000), updated_at: ago(9000) }));
const eggs = [
  { id: 1, uuid: '5da37ef6-58da-4169-90a6-e683e1721247', name: 'Paper', nest: 1, author: 'parker@pterodactyl.io', description: 'High performance Spigot fork that aims to fix gameplay and mechanics inconsistencies.', docker_image: 'ghcr.io/pterodactyl/yolks:java_21', docker_images: { 'Java 21': 'ghcr.io/pterodactyl/yolks:java_21', 'Java 17': 'ghcr.io/pterodactyl/yolks:java_17' }, config: { files: { 'server.properties': { parser: 'properties', find: { 'server-ip': '0.0.0.0', 'server-port': '{{server.build.default.port}}' } } }, startup: { done: ')! For help, type ' }, stop: 'stop', logs: {}, file_denylist: [], extends: null }, startup: 'java -Xms128M -XX:MaxRAMPercentage=95.0 -Dterminal.jline=false -jar {{SERVER_JARFILE}}', script: { privileged: true, install: '#!/bin/ash\n# Paper Installation Script\nPROJECT=paper\ncd /mnt/server\n\nif [ -n "${DL_PATH}" ]; then\n  echo "Using supplied download url: ${DL_PATH}"\n  DOWNLOAD_URL=$(eval echo $(echo ${DL_PATH} | sed -e \'s/{{/${/g\' -e \'s/}}/}/g\'))\nfi\n\ncurl -o ${SERVER_JARFILE} ${DOWNLOAD_URL}\necho "eula=true" > eula.txt\n', entry: 'ash', container: 'ghcr.io/pterodactyl/installers:alpine', extends: null }, created_at: ago(99999), updated_at: ago(500), relationships: { variables: list('egg_variable', eggVars) } },
  { id: 2, uuid: 'egg-2', name: 'Velocity', nest: 1, author: 'parker@pterodactyl.io', description: 'Modern, high-performance Minecraft proxy.', docker_image: 'ghcr.io/pterodactyl/yolks:java_21', docker_images: { 'Java 21': 'ghcr.io/pterodactyl/yolks:java_21' }, config: { files: {}, startup: { done: 'Done' }, stop: 'end', logs: {}, file_denylist: [], extends: null }, startup: 'java -Xms128M -jar {{SERVER_JARFILE}}', script: { privileged: true, install: '#!/bin/bash\n', entry: 'bash', container: 'ghcr.io/pterodactyl/installers:debian', extends: null }, created_at: ago(99999), updated_at: ago(500), relationships: { variables: list('egg_variable', eggVars.slice(0, 2)) } },
];
const nests = [
  { id: 1, uuid: 'nest-1', author: 'support@pterodactyl.io', name: 'Minecraft', description: 'Minecraft - the classic game from Mojang.', created_at: ago(99999), updated_at: ago(99999) },
  { id: 2, uuid: 'nest-2', author: 'support@pterodactyl.io', name: 'Source Engine', description: 'Includes support for most Source Dedicated Server games.', created_at: ago(99999), updated_at: ago(99999) },
];
const adminServers = servers.map((s, i) => ({ id: s.internal_id, external_id: null, uuid: s.uuid, identifier: s.identifier, name: s.name, description: s.description, status: s.status, suspended: false, limits: s.limits, feature_limits: s.feature_limits, user: i === 1 ? 2 : 1, node: i < 2 ? 1 : 2, allocation: i === 0 ? 1 : 10 + i, nest: 1, egg: i === 2 ? 2 : 1, container: { startup_command: eggs[0].startup, image: s.docker_image, installed: s.status ? 0 : 1, environment: Object.fromEntries(vars.map((v) => [v.env_variable, v.server_value])) }, updated_at: ago(60), created_at: ago(9000 * (i + 1)) }));
const nodeAllocs = Array.from({ length: 24 }, (_, i) => ({ id: 100 + i, ip: '10.0.0.5', alias: i < 12 ? 'play.example.net' : null, port: 25565 + i, notes: null, assigned: i < 3 }));

function withRel(s) {
  const owner = users.find((u) => u.id === s.user);
  const node = nodes.find((n) => n.id === s.node);
  const a = s.id === 1 ? allocs.map((x) => ({ id: x.id, ip: x.ip, alias: x.ip_alias, port: x.port, notes: x.notes, assigned: true })) : [{ id: s.allocation, ip: '10.0.0.5', alias: null, port: 25570 + s.id, notes: null, assigned: true }];
  return { ...s, relationships: { user: item('user', owner), node: item('node', node), allocations: list('allocation', a), egg: item('egg', eggs.find((e) => e.id === s.egg)), nest: item('nest', nests[0]), variables: list('server_variable', eggVars) } };
}

const activityRows = [
  ['server:console.command', { command: 'say Restarting in 5 minutes' }, 3],
  ['server:file.write', { file: '/server.properties' }, 12],
  ['server:power.restart', {}, 25],
  ['server:backup.complete', { name: 'Nightly', identifier: 'b1' }, 240],
  ['server:file.rename', { directory: '/plugins', files: [{ from: 'Old.jar', to: 'Old.jar.disabled' }] }, 600],
  ['server:subuser.create', { email: 'mara@example.com' }, 1600],
].map(([event, properties, m], i) => ({ id: `a${i}`, batch: null, event, is_api: i === 2, ip: '203.0.113.7', description: null, properties, has_additional_metadata: false, timestamp: ago(m), relationships: { actor: item('user', { username: 'admin', email: 'admin@example.com' }) } }));

const backups = [
  { uuid: 'b1', is_successful: true, is_locked: true, name: 'Before 1.21.4 update', ignored_files: [], checksum: 'sha1:4b825dc642cb6eb9a060e54bf8d69288fbee4904', bytes: 1532000000, created_at: ago(2000), completed_at: ago(1990) },
  { uuid: 'b2', is_successful: true, is_locked: false, name: 'Nightly 2026-12-27', ignored_files: [], checksum: 'sha1:9f8e7d6c5b4a', bytes: 1610000000, created_at: ago(900), completed_at: ago(895) },
  { uuid: 'b3', is_successful: false, is_locked: false, name: 'Nightly 2026-12-26', ignored_files: [], checksum: null, bytes: 0, created_at: ago(2400), completed_at: ago(2399) },
];
const schedules = [
  { id: 1, name: 'Nightly restart', cron: { minute: '0', hour: '4', day_of_month: '*', month: '*', day_of_week: '*' }, is_active: true, is_processing: false, only_when_online: true, last_run_at: ago(600), next_run_at: new Date(Date.now() + 3600e3 * 7).toISOString(), created_at: ago(9999), updated_at: ago(99),
    relationships: { tasks: list('schedule_task', [
      { id: 1, sequence_id: 1, action: 'command', payload: 'say Restarting in 60 seconds', time_offset: 0, is_queued: false, continue_on_failure: false, created_at: ago(9999), updated_at: ago(9999) },
      { id: 2, sequence_id: 2, action: 'backup', payload: '', time_offset: 60, is_queued: false, continue_on_failure: true, created_at: ago(9999), updated_at: ago(9999) },
      { id: 3, sequence_id: 3, action: 'power', payload: 'restart', time_offset: 10, is_queued: false, continue_on_failure: false, created_at: ago(9999), updated_at: ago(9999) },
    ]) } },
  { id: 2, name: 'Announce Discord', cron: { minute: '*/30', hour: '*', day_of_month: '*', month: '*', day_of_week: '*' }, is_active: false, is_processing: false, only_when_online: true, last_run_at: null, next_run_at: null, created_at: ago(9999), updated_at: ago(99), relationships: { tasks: list('schedule_task', []) } },
];

function send(res, status, body, headers = {}) {
  const isStr = typeof body === 'string';
  res.writeHead(status, { 'Content-Type': isStr ? 'text/plain' : 'application/json', ...headers });
  res.end(status === 204 ? undefined : isStr ? body : JSON.stringify(body));
}
const notFound = (res) => send(res, 404, { errors: [{ code: 'NotFoundHttpException', status: '404', detail: 'The requested resource could not be found on the server.' }] });

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url, `http://${req.headers.host}`);
  const p = url.pathname;
  const m = req.method;
  let raw = '';
  for await (const c of req) raw += c;
  let body = {};
  try { body = raw ? JSON.parse(raw) : {}; } catch { body = raw; }

  if (p === '/sanctum/csrf-cookie') return send(res, 204, null, { 'Set-Cookie': 'XSRF-TOKEN=mock-token; Path=/' });
  if (p === '/api/ribbon/config') return send(res, 200, { name: 'Ribbon', locale: 'en', version: '0.1.0', recaptcha: { enabled: false, site_key: '' }, look });
  if (p === '/api/application/theme') {
    if (m === 'PUT') look = body.look;
    return send(res, 200, { look });
  }
  if (p === '/auth/login' && m === 'POST') {
    if (body.password !== 'Password123') return send(res, 422, { errors: [{ code: 'DisplayException', status: '422', detail: 'These credentials do not match our records.' }] });
    loggedIn = true;
    return send(res, 200, { data: { complete: true, intended: '/', user: { ...me, root_admin: true, use_totp: false } } }, { 'Set-Cookie': 'session=mock; Path=/; HttpOnly' });
  }
  if (p === '/auth/logout') { loggedIn = false; return send(res, 204, null); }
  if (!loggedIn && p.startsWith('/api/')) return send(res, 401, { errors: [{ code: 'AuthenticationException', status: '401', detail: 'Unauthenticated.' }] });

  // ---- client ----
  if (p === '/api/client/account') return send(res, 200, item('user', me));
  if (p === '/api/client/account/two-factor' && m === 'GET') return send(res, 200, { data: { image_url_data: 'otpauth://totp/Ribbon:admin%40example.com?secret=JBSWY3DPEHPK3PXP&issuer=Ribbon' } });
  if (p === '/api/client/account/api-keys') return send(res, 200, list('api_key', [{ identifier: 'ptlc_8Hk2', description: 'Deploy script', allowed_ips: [], last_used_at: ago(80), created_at: ago(5000) }]));
  if (p === '/api/client/account/ssh-keys') return send(res, 200, list('ssh_key', [{ name: 'laptop', fingerprint: 'SHA256:2a4f0f6pB0lO0l5v3aQ7mK3n1xV0c8y2Z9e4r7t6u5w', public_key: 'ssh-ed25519 AAAA...', created_at: ago(7000) }]));
  if (p === '/api/client/account/activity') return send(res, 200, list('activity_log', activityRows));
  if (p === '/api/client/permissions') return send(res, 200, { object: 'system_permissions', attributes: { permissions: perms } });
  if (p === '/api/client/server-list/live') {
    const ids = (url.searchParams.get('servers') || '').split(',');
    const all = servers.map((s) => ({ s, l: liveOf(s) }));
    const on = all.filter((x) => x.l.state === 'running');
    const sum = (f) => on.reduce((n, x) => n + f(x.l), 0);
    return send(res, 200, {
      servers: Object.fromEntries(all.filter((x) => ids.includes(x.s.identifier)).map((x) => [x.s.identifier, x.l])),
      total: { servers: all.length, running: on.length, unknown: 0, cpu: sum((l) => l.cpu), memory: sum((l) => l.memory), memory_limit: servers.reduce((n, s) => n + s.limits.memory * 1048576, 0), players: sum((l) => l.players?.online || 0), players_on: on.filter((x) => x.l.players).length, next: { name: 'Nightly restart', at: ago(-190), server: servers[0].name } },
    });
  }
  if (p === '/api/client/server-list' && m === 'PUT') {
    if (body.groups && body.version !== saved.version) return send(res, 409, { errors: [{ code: 'ConflictHttpException', status: '409', detail: 'The list was changed somewhere else in the meantime.' }] });
    if (body.groups) saved = { ...saved, version: saved.version + 1, groups: body.groups };
    if (body.sort) saved.sort = body.sort;
    return send(res, 200, { version: saved.version, sort: saved.sort });
  }
  if (p === '/api/client/server-list') return send(res, 200, { ...saved, groups: saved.groups.map((g) => ({ ...g, servers: g.servers.map((u) => servers.find((s) => s.uuid === u)).map((s) => ({ uuid: s.uuid, identifier: s.identifier, name: s.name, node: s.node })) })) });
  if (p === '/api/client') {
    const q = (url.searchParams.get('filter[*]') || '').toLowerCase();
    const found = servers.filter((s) => !q || s.name.toLowerCase().includes(q));
    if (url.searchParams.get('include') !== 'owner') return send(res, 200, url.searchParams.get('arrange') ? arranged(url, found) : list('server', found));
    const withOwner = found.map((s) => {
      const u = users.find((u) => u.id === adminServers.find((a) => a.uuid === s.uuid)?.user) || users[s.internal_id % users.length];
      return { ...s, server_owner: u.id === me.id, relationships: { ...s.relationships, owner: { object: 'user', attributes: { id: u.id, uuid: u.uuid, username: u.username, email: u.email, name: `${u.first_name} ${u.last_name}` } } } };
    });
    return send(res, 200, list('server', withOwner.sort((a, b) => b.server_owner - a.server_owner || a.relationships.owner.attributes.id - b.relationships.owner.attributes.id)));
  }
  let mm = p.match(/^\/api\/client\/servers\/([^/]+)(\/.*)?$/);
  if (mm) {
    const s = servers.find((x) => x.identifier === mm[1] || x.uuid === mm[1]);
    if (!s) return notFound(res);
    const sub = mm[2] || '';
    if (!sub) return send(res, 200, item('server', s, { is_server_owner: true, user_permissions: ['*'] }));
    if (sub === '/resources') {
      const st = states[s.identifier];
      const on = st === 'running';
      return send(res, 200, item('stats', { current_state: st, is_suspended: false, resources: { memory_bytes: on ? 2.1e9 + Math.random() * 3e8 : 0, cpu_absolute: on ? 18 + Math.random() * 30 : 0, disk_bytes: 3.4e9, network_rx_bytes: 1.2e8, network_tx_bytes: 4.5e8, uptime: on ? 9.3e6 : 0 } }));
    }
    if (sub === '/websocket') return send(res, 200, { data: { token: 'mock-jwt', socket: `ws://127.0.0.1:${PORT}/api/servers/${s.uuid}/ws` } });
    if (sub === '/files/list') return send(res, 200, list('file_object', fileObjs(url.searchParams.get('directory') || '/')));
    if (sub === '/files/contents') return send(res, 200, contents[url.searchParams.get('file')] ?? '# empty file\n');
    if (sub === '/files/write') { contents[url.searchParams.get('file')] = raw; return send(res, 204, null); }
    if (sub.startsWith('/files/')) return send(res, 204, null);
    if (sub === '/databases') return send(res, 200, list('server_database', [{ id: 'db1', host: { address: '10.0.0.9', port: 3306 }, name: 's1_luckperms', username: 'u1_Xk2pQ', connections_from: '%', max_connections: 0, relationships: { password: item('database_password', { password: 'pS8x!kq2Lm9zR4' }) } }]));
    if (sub === '/schedules') return send(res, 200, list('server_schedule', schedules));
    mm = sub.match(/^\/schedules\/(\d+)$/);
    if (mm) return send(res, 200, item('server_schedule', schedules.find((x) => x.id === Number(mm[1]))));
    if (sub === '/users') return send(res, 200, list('server_subuser', [{ uuid: 'su1', username: 'mara', email: 'mara@example.com', image: '', '2fa_enabled': false, created_at: ago(4000), permissions: ['websocket.connect', 'control.console', 'control.start', 'file.read', 'file.read-content'] }, { uuid: 'su2', username: 'jonas', email: 'jonas@example.org', image: '', '2fa_enabled': true, created_at: ago(2000), permissions: ['websocket.connect', 'backup.read', 'backup.create'] }]));
    if (sub === '/backups') return send(res, 200, list('backup', backups));
    if (sub === '/network/allocations') return send(res, 200, list('allocation', allocs));
    if (sub === '/startup') return send(res, 200, list('egg_variable', vars, { startup_command: 'java -Xms128M -XX:MaxRAMPercentage=95.0 -Dterminal.jline=false -jar server.jar', docker_images: eggs[0].docker_images }));
    if (sub === '/activity') return send(res, 200, list('activity_log', activityRows));
    return send(res, 204, null);
  }

  // ---- application ----
  if (p.startsWith('/api/application/update')) return send(res, 200, { current: '0.1.0', commit: null, arch: 'x86_64', repository: 'rexsystems/ribbon', check: { current: '0.1.0', latest: '0.1.3', update_available: true, release_url: 'https://github.com/rexsystems/ribbon/releases/tag/v0.1.3', notes: 'Mock release notes.', published_at: new Date().toISOString(), checked_at: new Date().toISOString(), error: null }, self_update: { available: false, reason: 'The ribbon-update service isn\'t installed.' }, commands: { panel: 'sudo ribbon update', wings: 'sudo ribbon-wings update' }, status: null });
  if (p === '/api/application/overview') return send(res, 200, { version: '0.1.0', counts: { users: users.length, servers: servers.length, nodes: nodes.length, locations: locations.length, nests: nests.length, eggs: eggs.length } });
  if (p === '/api/application/settings') return send(res, 200, { app_name: 'Ribbon', locale: 'en', require_2fa: 1, recaptcha_enabled: false, recaptcha_site_key: '', mail_from_address: 'no-reply@example.net', mail_from_name: 'Ribbon', allocation_auto_enabled: true, allocation_auto_start: 25565, allocation_auto_end: 25665, client_allocations_enabled: true });
  if (p === '/api/application/api-keys') return send(res, 200, list('api_key', [{ identifier: 'ptla_Q2xk', memo: 'WHMCS', allowed_ips: [], last_used_at: ago(30), created_at: ago(30000) }]));
  if (p === '/api/application/users') {
    const f = (url.searchParams.get('filter[username]') || url.searchParams.get('filter[email]') || '').toLowerCase();
    return send(res, 200, list('user', users.filter((u) => !f || u.username.includes(f) || u.email.includes(f)).map((u) => ({ ...u, relationships: { servers: list('server', adminServers.filter((s) => s.user === u.id)) } }))));
  }
  mm = p.match(/^\/api\/application\/users\/(\d+)$/);
  if (mm) return send(res, 200, item('user', { ...users.find((u) => u.id === Number(mm[1])), relationships: { servers: list('server', adminServers.filter((s) => s.user === Number(mm[1]))) } }));
  if (p === '/api/application/locations') return send(res, 200, list('location', locations.map((l) => ({ ...l, relationships: { nodes: list('node', nodes.filter((n) => n.location_id === l.id)), servers: list('server', []) } }))));
  if (p === '/api/application/nodes') return send(res, 200, list('node', nodes.map((n) => ({ ...n, relationships: { location: item('location', locations[n.location_id - 1]), servers: list('server', adminServers.filter((s) => s.node === n.id)) } }))));
  mm = p.match(/^\/api\/application\/nodes\/(\d+)(\/.*)?$/);
  if (mm) {
    const n = nodes.find((x) => x.id === Number(mm[1]));
    const sub = mm[2] || '';
    if (sub === '/system') return n.id === 2 ? send(res, 200, { online: false }) : send(res, 200, { online: true, version: '1.11.13', kernel_version: '6.8.0-49-generic', architecture: 'amd64', os: 'linux', cpu_count: 32 });
    if (sub === '/configuration') return send(res, 200, { debug: false, uuid: n.uuid, token_id: 'Zk3nQ0xR8pTv2Ld1', token: 'mock-daemon-token-value-not-real', api: { host: '0.0.0.0', port: n.daemon_listen, ssl: { enabled: true, cert: `/etc/letsencrypt/live/${n.fqdn}/fullchain.pem`, key: `/etc/letsencrypt/live/${n.fqdn}/privkey.pem` }, upload_limit: 100 }, system: { data: n.daemon_base, sftp: { bind_port: n.daemon_sftp } }, allowed_mounts: [], remote: 'http://127.0.0.1:5173' });
    if (sub === '/allocations') return send(res, 200, list('allocation', nodeAllocs.map((a) => ({ ...a, relationships: a.assigned ? { server: item('server', adminServers[a.id - 100] || adminServers[0]) } : {} }))));
    return send(res, 200, item('node', { ...n, relationships: { location: item('location', locations[n.location_id - 1]), servers: list('server', adminServers.filter((s) => s.node === n.id)) } }));
  }
  if (p === '/api/application/servers' && m === 'GET') return send(res, 200, list('server', adminServers.map(withRel)));
  mm = p.match(/^\/api\/application\/servers\/(\d+)(\/.*)?$/);
  if (mm) {
    const s = adminServers.find((x) => x.id === Number(mm[1]));
    if ((mm[2] || '') === '/databases') return send(res, 200, list('server_database', []));
    return send(res, 200, item('server', withRel(s)));
  }
  if (p === '/api/application/nests') return send(res, 200, list('nest', nests.map((n) => ({ ...n, relationships: { eggs: list('egg', eggs.filter((e) => e.nest === n.id)), servers: list('server', n.id === 1 ? adminServers : []) } }))));
  mm = p.match(/^\/api\/application\/nests\/(\d+)\/eggs(?:\/(\d+))?$/);
  if (mm) return mm[2] ? send(res, 200, item('egg', eggs.find((e) => e.id === Number(mm[2])))) : send(res, 200, list('egg', eggs.filter((e) => e.nest === Number(mm[1]))));
  mm = p.match(/^\/api\/application\/nests\/(\d+)$/);
  if (mm) return send(res, 200, item('nest', { ...nests[Number(mm[1]) - 1], relationships: { eggs: list('egg', eggs.filter((e) => e.nest === Number(mm[1]))), servers: list('server', []) } }));
  if (p === '/api/application/database-hosts') return send(res, 200, list('database_host', [{ id: 1, name: 'MariaDB FRA', host: '10.0.0.9', port: 3306, username: 'pterodactyl', node: 1, node_id: 1, created_at: ago(9000), updated_at: ago(9000), relationships: { databases: list('server_database', [{}, {}, {}]) } }]));
  if (p === '/api/application/mounts') return send(res, 200, list('mount', [{ id: 1, uuid: 'm1', name: 'Shared maps', description: 'Read-only world templates', source: '/srv/maps', target: '/home/container/maps', read_only: true, user_mountable: false, relationships: { eggs: list('egg', [eggs[0]]), nodes: list('node', [nodes[0]]), servers: list('server', [adminServers[0]]) } }]));
  if (m !== 'GET') return send(res, 204, null);
  if (process.env.MOCK_DIST && !p.startsWith('/api/')) {
    const name = /^\/(assets\/)?[\w.-]+$/.test(p) && existsSync(new URL(`../dist${p}`, import.meta.url)) ? p : '/index.html';
    const types = { '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.html': 'text/html' };
    return send(res, 200, readFileSync(fileURLToPath(new URL(`../dist${name}`, import.meta.url)), 'utf8'), { 'Content-Type': types[extname(name)] || 'application/octet-stream' });
  }
  return notFound(res);
});

// daemon websocket
const wss = new WebSocketServer({ noServer: true });
server.on('upgrade', (req, socket, head) => {
  if (!/\/ws$/.test(req.url)) return socket.destroy();
  wss.handleUpgrade(req, socket, head, (ws) => {
    const uuid = req.url.split('/')[3];
    const s = servers.find((x) => x.uuid === uuid);
    let state = states[s?.identifier] || 'offline';
    let rx = 1.2e8, tx = 4.5e8, up = 9.3e6;
    const emit = (event, ...args) => ws.readyState === 1 && ws.send(JSON.stringify({ event, args }));
    const log = [
      '[12:00:01 INFO]: Starting minecraft server version 1.21.4',
      '[12:00:01 INFO]: Loading properties',
      '[12:00:01 INFO]: This server is running Paper version 1.21.4-232 (MC: 1.21.4)',
      '[12:00:02 INFO]: Server Ping Player Sample Count: 12',
      '[12:00:02 INFO]: Using 4 threads for Netty based IO',
      '[12:00:03 INFO]: Default game type: SURVIVAL',
      '[12:00:03 INFO]: Generating keypair',
      '[12:00:03 INFO]: Starting Minecraft server on 0.0.0.0:25565',
      '[12:00:04 INFO]: [LuckPerms] Loading server plugin LuckPerms v5.4.145',
      '[12:00:04 INFO]: [EssentialsX] Loading server plugin Essentials v2.21.0',
      '[12:00:06 INFO]: Preparing level "world"',
      '[12:00:09 INFO]: Preparing spawn area: 100%',
      '[12:00:09 INFO]: Done (8.412s)! For help, type "help"',
      '[12:14:22 INFO]: \x1b[32mMara\x1b[0m joined the game',
      '[12:15:03 INFO]: <Mara> anyone want to go to the nether?',
      '[12:20:41 WARN]: \x1b[33mCan\'t keep up! Is the server overloaded? Running 2140ms or 42 ticks behind\x1b[0m',
      '[12:21:10 INFO]: Jonas joined the game',
    ];
    ws.on('message', (data) => {
      const msg = JSON.parse(String(data));
      if (msg.event === 'auth') { emit('auth success'); emit('status', state); }
      if (msg.event === 'send logs') log.forEach((l) => emit('console output', l));
      if (msg.event === 'send command') emit('console output', `> ${msg.args[0]}`, `[12:30:00 INFO]: Unknown command. Type "/help" for help.`);
      if (msg.event === 'set state') {
        const sig = msg.args[0];
        state = sig === 'start' || sig === 'restart' ? 'starting' : 'stopping';
        emit('status', state);
        setTimeout(() => { state = sig === 'stop' || sig === 'kill' ? 'offline' : 'running'; emit('status', state); }, 1500);
      }
    });
    let t = 0;
    const timer = setInterval(() => {
      t++;
      if (state !== 'running') return;
      rx += 40000 + Math.random() * 90000; tx += 120000 + Math.random() * 260000; up += 2000;
      emit('stats', JSON.stringify({ memory_bytes: 2.2e9 + Math.sin(t / 5) * 2.5e8 + Math.random() * 6e7, memory_limit_bytes: 8.6e9, cpu_absolute: 22 + Math.sin(t / 3) * 12 + Math.random() * 10, network: { rx_bytes: rx, tx_bytes: tx }, disk_bytes: 3.4e9, uptime: up, state }));
    }, 2000);
    ws.on('close', () => clearInterval(timer));
  });
});

server.listen(PORT, '127.0.0.1', () => console.log(`mock panel on http://127.0.0.1:${PORT}`));
