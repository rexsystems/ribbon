#!/usr/bin/env python3
"""Client API compatibility check: Pterodactyl (reference) vs Ribbon.

Both panels run on databases cloned from the same snapshot (plus the fixtures
below) with the same APP_KEY, so the same API keys work on both. Every request
goes to both panels in the same order and the responses (status + JSON) are
compared after replacing panel URLs and masking values that are random or
time dependent for rows created during the run.

    REF=http://127.0.0.1:8093 RX=http://127.0.0.1:8102 python3 tests/compat/client_compat.py

A private reference copy (with bcmath, needed for database hashids) is started with:
    cd /home/user/ref/ptero-live && DB_DATABASE=rx_client_ref DB_USERNAME=root DB_PASSWORD=root \\
        APP_URL=http://127.0.0.1:8093 PHP_CLI_SERVER_WORKERS=4 php artisan serve --host=127.0.0.1 --port=8093

With RX_BIN and RX_ENV set the script restarts Ribbon itself (fresh rate
limiters), and it clears the reference's cache before running.

Daemon-backed endpoints are compared against an unreachable node (both panels
must report the same connection error); the live daemon flow is covered by
tests/compat/client_e2e.py.
"""
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request

REF = os.environ.get("REF", "http://127.0.0.1:8093")
RX = os.environ.get("RX", "http://127.0.0.1:8102")
SRC_DB = os.environ.get("SRC_DB", "panel")
REF_DB = os.environ.get("REF_DB", "rx_client_ref")
RX_DB = os.environ.get("RX_DB", "rx_client")
REF_DIR = os.environ.get("REF_DIR", "/home/user/ref/ptero-live")
ENV_FILE = os.environ.get("REF_ENV", "/home/user/ref/ptero-live/.env")
RX_BIN = os.environ.get("RX_BIN")
RX_ENV = os.environ.get("RX_ENV")
KEYS_FILE = os.environ.get("KEYS", "/home/user/ref/keys.txt")
SSH_KEYS = os.environ.get("SSH_KEYS", "/tmp/rxc/keys.json")
ONLY = os.environ.get("ONLY")
VERBOSE = os.environ.get("VERBOSE")

KEYS = dict(l.strip().split("=", 1) for l in open(KEYS_FILE) if "=" in l)
ADMIN = KEYS["CLIENT"]
APP = KEYS["APP"]


def mk(ident, tok):
    assert len(ident) == 16 and len(tok) == 32
    return ident + tok


BOB = mk("ptlc_bobclient01", "b" * 32)
CAROL = mk("ptlc_carolclient", "c" * 32)
DAVE = mk("ptlc_daveclient1", "d" * 32)
ERIN = mk("ptlc_erinclient1", "e" * 32)
PW_HASH = "$2y$10$86p.5m4mWxiK/M8jYxHzKOwpwUNCaTXNvgC9UwfXXsc6ALUZYgNYO"  # Password123
NODE_TOKEN = "n" * 64

VOLATILE = {"created_at", "updated_at", "timestamp", "token", "secret", "secret_token", "image_url_data", "tokens", "last_run_at", "next_run_at", "uuid", "username", "password", "image", "last_used_at", "identifier"}


def mariadb(db, sql):
    subprocess.run(["docker", "exec", "-i", "ptero-db", "mariadb", "-uroot", "-proot", db], input=sql.encode(), check=True)


def encrypt(*values):
    php = r'''
$env = file_get_contents($argv[1]);
preg_match('/^APP_KEY=base64:(.*)$/m', $env, $m);
$key = base64_decode(trim($m[1]));
foreach (array_slice($argv, 2) as $v) {
  $iv = random_bytes(16);
  $value = openssl_encrypt(serialize($v), 'AES-256-CBC', $key, 0, $iv);
  $ivb = base64_encode($iv);
  $mac = hash_hmac('sha256', $ivb.$value, $key);
  echo base64_encode(json_encode(['iv'=>$ivb,'value'=>$value,'mac'=>$mac,'tag'=>''], JSON_UNESCAPED_SLASHES)), "\n";
}'''
    return subprocess.run(["php", "-r", php, ENV_FILE, *values], capture_output=True, check=True).stdout.decode().split()


def sql_str(s):
    return "'" + s.replace("\\", "\\\\").replace("'", "\\'") + "'"


def fixtures_sql(ssh):
    toks = encrypt(BOB[16:], CAROL[16:], DAVE[16:], ERIN[16:], NODE_TOKEN, "root", "dbpass-fixture")
    bob_t, carol_t, dave_t, erin_t, node_t, root_t, db_t = toks
    T = "'2026-12-01 10:00:00'"
    F = "'2030-01-01 03:00:00'"
    ed = ssh["ed_pkcs8"]
    return f"""
SET FOREIGN_KEY_CHECKS=1;
INSERT INTO users (id, external_id, uuid, username, email, name_first, name_last, password, language, root_admin, use_totp, gravatar, created_at, updated_at) VALUES
 (60, NULL, '0c0c0c0c-0000-4000-8000-000000000060', 'bob', 'bob@example.com', 'Bob', 'Builder', '{PW_HASH}', 'en', 0, 0, 1, {T}, {T}),
 (61, NULL, '0c0c0c0c-0000-4000-8000-000000000061', 'carol', 'carol@example.com', 'Carol', 'C', '{PW_HASH}', 'en', 0, 0, 1, {T}, {T}),
 (62, NULL, '0c0c0c0c-0000-4000-8000-000000000062', 'dave', 'dave@example.com', 'Dave', 'D', '{PW_HASH}', 'en', 0, 0, 1, {T}, {T}),
 (63, NULL, '0c0c0c0c-0000-4000-8000-000000000063', 'erin', 'Erin@Example.com', 'Erin', 'E', '{PW_HASH}', 'en', 0, 0, 1, {T}, {T});
INSERT INTO api_keys (user_id, key_type, identifier, token, allowed_ips, memo, created_at, updated_at, r_servers, r_nodes, r_allocations, r_users, r_locations, r_nests, r_eggs, r_database_hosts, r_server_databases) VALUES
 (60, 1, '{BOB[:16]}', '{bob_t}', '[]', 'bob', {T}, {T}, 0,0,0,0,0,0,0,0,0),
 (61, 1, '{CAROL[:16]}', '{carol_t}', '[]', 'carol', {T}, {T}, 0,0,0,0,0,0,0,0,0),
 (62, 1, '{DAVE[:16]}', '{dave_t}', '["127.0.0.1","10.0.0.0/8"]', 'dave', {T}, {T}, 0,0,0,0,0,0,0,0,0),
 (63, 1, '{ERIN[:16]}', '{erin_t}', '[]', 'erin', {T}, {T}, 0,0,0,0,0,0,0,0,0);
INSERT INTO locations (id, short, `long`, created_at, updated_at) VALUES (60, 'cl', 'Client land', {T}, {T});
INSERT INTO nodes (id, uuid, public, name, description, location_id, fqdn, scheme, behind_proxy, maintenance_mode, memory, memory_overallocate, disk, disk_overallocate, upload_size, daemon_token_id, daemon_token, daemonListen, daemonSFTP, daemonBase, created_at, updated_at) VALUES
 (60, '0e0e0e0e-0000-4000-8000-000000000060', 1, 'ribbon-wings-client', NULL, 60, '127.0.0.1', 'http', 0, 0, 8192, 0, 50000, 0, 100, 'clienttokenid060', '{node_t}', 8085, 2025, '/srv/daemon', {T}, {T}),
 (61, '0e0e0e0e-0000-4000-8000-000000000061', 1, 'offline', NULL, 60, 'offline.invalid', 'https', 0, 0, 8192, 0, 50000, 0, 100, 'clienttokenid061', '{node_t}', 8099, 2099, '/srv/daemon', {T}, {T}),
 (62, '0e0e0e0e-0000-4000-8000-000000000062', 1, 'maint', NULL, 60, 'maint.invalid', 'https', 0, 1, 8192, 0, 50000, 0, 100, 'clienttokenid062', '{node_t}', 8099, 2099, '/srv/daemon', {T}, {T});
INSERT INTO allocations (id, node_id, ip, ip_alias, port, server_id, notes, created_at, updated_at) VALUES
 (600, 60, '127.0.0.1', NULL, 30600, NULL, 'primary', {T}, {T}),
 (601, 60, '127.0.0.1', 'alias.local', 30601, NULL, NULL, {T}, {T}),
 (602, 60, '127.0.0.1', NULL, 30602, NULL, NULL, {T}, {T}),
 (610, 61, '10.9.0.1', NULL, 31000, NULL, 'off', {T}, {T}),
 (611, 61, '10.9.0.1', NULL, 31001, NULL, NULL, {T}, {T}),
 (612, 61, '10.9.0.1', NULL, 31002, NULL, NULL, {T}, {T}),
 (613, 62, '10.9.0.2', NULL, 31003, NULL, NULL, {T}, {T}),
 (614, 61, '10.9.0.1', NULL, 31004, NULL, NULL, {T}, {T}),
 (615, 61, '10.9.0.1', NULL, 31005, NULL, NULL, {T}, {T}),
 (616, 61, '10.9.0.1', NULL, 31006, NULL, NULL, {T}, {T});
INSERT INTO eggs (id, uuid, nest_id, author, name, description, features, docker_images, file_denylist, update_url, config_files, config_startup, config_logs, config_stop, config_from, startup, script_container, copy_script_from, script_entry, script_is_privileged, script_install, created_at, updated_at, force_outgoing_ip)
 SELECT 60, 'eeeeeeee-0000-4000-8000-000000000060', 1, 'child@example.com', 'Child Egg', NULL, NULL, '{{"Java 17":"ghcr.io/pterodactyl/yolks:java_17","Java 21":"ghcr.io/pterodactyl/yolks:java_21"}}', '[]', NULL, '{{}}', NULL, NULL, NULL, 5, 'java -jar child.jar', 'alpine:3.4', 5, 'ash', 1, NULL, {T}, {T}, 0;
INSERT INTO egg_variables (id, egg_id, name, description, env_variable, default_value, user_viewable, user_editable, rules, created_at, updated_at) VALUES
 (7600, 15, 'Secret', 'hidden', 'SECRET', 'hush', 0, 0, 'nullable|string', {T}, {T}),
 (7601, 15, 'Read only', 'cannot edit', 'READONLY', 'ro', 1, 0, 'nullable|string', {T}, {T}),
 (7602, 15, 'Number', 'a number', 'NUMBER', '5', 1, 1, 'required|integer|between:1,10', {T}, {T});
INSERT INTO servers (id, external_id, uuid, uuidShort, node_id, name, description, status, skip_scripts, owner_id, memory, swap, disk, io, cpu, threads, oom_disabled, allocation_id, nest_id, egg_id, startup, image, allocation_limit, database_limit, backup_limit, created_at, updated_at, installed_at) VALUES
 (60, 'ext-60', '6e6e6e6e-0000-4000-8000-000000000060', '6e6e6e60', 60, 'Bob Alpha', 'main server', NULL, 0, 60, 512, 0, 1024, 500, 100, NULL, 1, 600, 1, 15, 'ash /home/container/server.sh {{{{SERVER_PORT}}}} {{{{GREETING}}}} {{{{SECRET}}}} {{{{SERVER_MEMORY}}}}', '~ribbon-wings/yolk:test', 3, 2, 2, {T}, {T}, {T}),
 (61, NULL, '6e6e6e6e-0000-4000-8000-000000000061', '6e6e6e61', 61, 'Bob Offline', '', NULL, 0, 60, 1024, -1, 2048, 500, 0, '0-1', 0, 610, 1, 60, 'java -jar {{{{SERVER_JARFILE}}}}', 'ghcr.io/pterodactyl/yolks:java_17', NULL, NULL, 0, {T}, {T}, {T}),
 (62, NULL, '6e6e6e6e-0000-4000-8000-000000000062', '6e6e6e62', 61, 'Bob Suspended', '', 'suspended', 0, 60, 128, 0, 128, 500, 0, NULL, 1, 611, 1, 15, 'x', '~ribbon-wings/yolk:test', NULL, NULL, 0, {T}, {T}, {T}),
 (63, NULL, '6e6e6e6e-0000-4000-8000-000000000063', '6e6e6e63', 61, 'Bob Installing', '', 'installing', 0, 60, 128, 0, 128, 500, 0, NULL, 1, 612, 1, 15, 'x', '~ribbon-wings/yolk:test', NULL, NULL, 0, {T}, {T}, NULL),
 (64, NULL, '6e6e6e6e-0000-4000-8000-000000000064', '6e6e6e64', 62, 'Bob Maint', '', NULL, 0, 60, 128, 0, 128, 500, 0, NULL, 1, 613, 1, 15, 'x', '~ribbon-wings/yolk:test', NULL, NULL, 0, {T}, {T}, {T}),
 (65, NULL, '6e6e6e6e-0000-4000-8000-000000000065', '6e6e6e65', 61, 'Bob Moving', '', NULL, 0, 60, 128, 0, 128, 500, 0, NULL, 1, 614, 1, 15, 'x', '~ribbon-wings/yolk:test', NULL, NULL, 0, {T}, {T}, {T}),
 (66, NULL, '6e6e6e6e-0000-4000-8000-000000000066', '6e6e6e66', 61, 'Admin Broken', 'reinstall failed', 'reinstall_failed', 1, 1, 128, 0, 128, 500, 0, NULL, 1, 615, 1, 15, 'x', 'custom/image:1', 1, 0, 1, {T}, {T}, {T});
UPDATE allocations SET server_id = 60 WHERE id IN (600, 601);
UPDATE allocations SET server_id = 61 WHERE id IN (610, 616);
UPDATE allocations SET server_id = 62 WHERE id = 611;
UPDATE allocations SET server_id = 63 WHERE id = 612;
UPDATE allocations SET server_id = 64 WHERE id = 613;
UPDATE allocations SET server_id = 65 WHERE id = 614;
UPDATE allocations SET server_id = 66 WHERE id = 615;
INSERT INTO server_variables (server_id, variable_id, variable_value, created_at, updated_at) VALUES
 (60, 75, 'hello', {T}, {T}), (60, 7600, 'topsecret', {T}, {T});
INSERT INTO server_variables (server_id, variable_id, variable_value, created_at, updated_at) SELECT 61, id, 'paper.jar', {T}, {T} FROM egg_variables WHERE egg_id = 5 AND env_variable = 'SERVER_JARFILE';
INSERT INTO server_transfers (id, server_id, successful, old_node, new_node, old_allocation, new_allocation, old_additional_allocations, new_additional_allocations, archived, created_at, updated_at) VALUES (60, 65, NULL, 61, 60, 614, 602, '[]', '[]', 0, {T}, {T});
INSERT INTO subusers (id, user_id, server_id, permissions, created_at, updated_at) VALUES
 (60, 61, 60, '["control.console","file.read","websocket.connect","user.read","user.create","user.update","schedule.read","backup.read","activity.read"]', {T}, {T}),
 (61, 61, 61, '["websocket.connect"]', {T}, {T}),
 (62, 62, 66, '["file.read"]', {T}, {T});
INSERT INTO database_hosts (id, name, host, port, username, password, max_databases, node_id, created_at, updated_at) VALUES (60, 'client-maria', '127.0.0.1', 3306, 'root', '{root_t}', NULL, 60, {T}, {T});
INSERT INTO `databases` (id, server_id, database_host_id, `database`, username, remote, password, max_connections, created_at, updated_at) VALUES (60, 60, 60, 's60_existing', 'u60_existing', '%', '{db_t}', 0, {T}, {T});
INSERT INTO schedules (id, server_id, name, cron_day_of_week, cron_month, cron_day_of_month, cron_hour, cron_minute, is_active, is_processing, only_when_online, last_run_at, next_run_at, created_at, updated_at) VALUES
 (60, 60, 'Nightly', '*', '*', '*', '3', '0', 1, 0, 1, NULL, {F}, {T}, {T}),
 (61, 61, 'Empty', '1', '*', '*', '*', '*/5', 0, 0, 0, {T}, {F}, {T}, {T});
INSERT INTO tasks (id, schedule_id, sequence_id, action, payload, time_offset, is_queued, continue_on_failure, created_at, updated_at) VALUES
 (600, 60, 1, 'command', 'say hi', 0, 0, 0, {T}, {T}),
 (601, 60, 2, 'power', 'restart', 5, 0, 1, {T}, {T});
INSERT INTO backups (id, server_id, uuid, upload_id, is_successful, is_locked, name, ignored_files, disk, checksum, bytes, completed_at, created_at, updated_at, deleted_at) VALUES
 (600, 60, 'bbbbbbbb-0000-4000-8000-000000000600', NULL, 1, 0, 'First', '["*.log"]', 'wings', 'sha1:abc', 1234, {T}, {T}, {T}, NULL),
 (601, 60, 'bbbbbbbb-0000-4000-8000-000000000601', NULL, 1, 1, 'Locked', '[]', 'wings', 'sha1:def', 99, {T}, {T}, {T}, NULL),
 (602, 61, 'bbbbbbbb-0000-4000-8000-000000000602', NULL, 0, 0, 'Failed', '[]', 'wings', NULL, 0, {T}, {T}, {T}, NULL),
 (603, 61, 'bbbbbbbb-0000-4000-8000-000000000603', NULL, 1, 0, 'Good', '[]', 'wings', 'sha1:x', 5, {T}, {T}, {T}, NULL),
 (604, 61, 'bbbbbbbb-0000-4000-8000-000000000604', NULL, 1, 0, 'Weird', '[]', 'ftp', NULL, 5, {T}, {T}, {T}, NULL),
 (605, 61, 'bbbbbbbb-0000-4000-8000-000000000605', NULL, 1, 0, 'Gone', '[]', 'wings', NULL, 5, {T}, {T}, {T}, {T}),
 (606, 66, 'bbbbbbbb-0000-4000-8000-000000000606', NULL, 1, 0, 'Admin', '[]', 'wings', NULL, 5, {T}, {T}, {T}, NULL),
 (607, 61, 'bbbbbbbb-0000-4000-8000-000000000607', NULL, 0, 0, 'Running', '[]', 'wings', NULL, 0, NULL, {T}, {T}, NULL);
INSERT INTO user_ssh_keys (id, user_id, name, fingerprint, public_key, created_at, updated_at, deleted_at) VALUES
 (60, 60, 'laptop', {sql_str(ssh['ed_fp'])}, {sql_str(ed)}, {T}, {T}, NULL);
INSERT INTO activity_logs (id, batch, event, ip, description, actor_type, actor_id, api_key_id, properties, timestamp) VALUES
 (6000, NULL, 'server:file.rename', '10.1.1.1', NULL, 'user', 60, NULL, '{{"directory":"a//b","files":[{{"from":"x","to":"y"}}],"ip":"1.2.3.4"}}', '2026-12-02 10:00:00'),
 (6001, NULL, 'user:api-key.create', '10.1.1.2', NULL, 'user', 60, NULL, '{{"identifier":"ptlc_old"}}', '2026-12-02 11:00:00'),
 (6002, NULL, 'server:file.upload', '10.1.1.3', NULL, 'user', 60, NULL, '[]', '2026-12-02 12:00:00'),
 (6003, NULL, 'server:console.command', '10.1.1.4', NULL, 'user', 1, 2, '{{"command":"stop","extra":1}}', '2026-12-02 13:00:00'),
 (6004, NULL, 'server:file.delete', '10.1.1.5', NULL, NULL, NULL, NULL, '{{"directory":"/","files":["a","b"]}}', '2026-12-02 14:00:00'),
 (6005, NULL, 'server:sftp.write', '10.1.1.6', NULL, 'user', 61, NULL, '{{"files":["a"],"files_count":1,"using_sftp":true}}', '2026-12-02 15:00:00');
INSERT INTO activity_log_subjects (activity_log_id, subject_id, subject_type) VALUES
 (6000, 60, 'server'), (6001, 60, 'user'), (6002, 60, 'server'),
 (6003, 60, 'server'), (6004, 60, 'server'), (6005, 60, 'server'), (6000, 60, 'user');
"""


def clone():
    ssh = json.load(open(SSH_KEYS))
    sql = fixtures_sql(ssh)
    for db in (REF_DB, RX_DB):
        subprocess.run(["docker", "exec", "ptero-db", "sh", "-c", f"mariadb -uroot -proot -e 'CREATE DATABASE IF NOT EXISTS {db}' && mariadb-dump -uroot -proot {SRC_DB} | mariadb -uroot -proot {db}"], check=True)
        mariadb(db, sql)
    mariadb("mysql", "DROP USER IF EXISTS 'u60_existing'@'%'; CREATE USER 'u60_existing'@'%' IDENTIFIED BY 'x'; CREATE DATABASE IF NOT EXISTS s60_existing;")
    env = dict(os.environ, DB_DATABASE=REF_DB, DB_USERNAME="root", DB_PASSWORD="root")
    subprocess.run(["php", "artisan", "cache:clear"], cwd=REF_DIR, env=env, capture_output=True)
    if RX_BIN and RX_ENV:
        subprocess.run(["pkill", "-f", f"{RX_BIN} --env {RX_ENV}"])
        time.sleep(0.5)
        log = open("/tmp/rx-client-compat.log", "w")
        subprocess.Popen([RX_BIN, "--env", RX_ENV, "serve"], stdout=log, stderr=log)
        for _ in range(50):
            try:
                urllib.request.urlopen(RX + "/healthz", timeout=1)
                break
            except Exception:
                time.sleep(0.2)
    return ssh


def call(base, method, path, key=ADMIN, body=None, raw=None, ctype=None):
    url = base + "/api/client" + (path if path != "/" and not path.startswith("/?") else path[1:])
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(url, data=data, method=method)
    if key:
        req.add_header("Authorization", f"Bearer {key}")
    req.add_header("Accept", "application/json")
    if data is not None:
        req.add_header("Content-Type", ctype or "application/json")
    try:
        with urllib.request.urlopen(req, timeout=90) as r:
            status, b, headers = r.status, r.read(), r.headers
    except urllib.error.HTTPError as e:
        status, b, headers = e.code, e.read(), e.headers
    text = b.decode(errors="replace")
    try:
        parsed = json.loads(b) if b.strip() else None
    except Exception:
        parsed = {"__text__": text[:500], "__type__": (headers.get("Content-Type") or "").split(";")[0]}
    return status, parsed


TOKEN_RE = re.compile(r"token=[A-Za-z0-9_\-.]+")


def normalize(v, volatile):
    if isinstance(v, dict):
        out = {}
        for k, x in v.items():
            if volatile and k in VOLATILE and x is not None:
                out[k] = "<volatile>"
            elif k == "token" and isinstance(x, str) and x.count(".") == 2:
                out[k] = "<jwt>"
            else:
                out[k] = normalize(x, volatile)
        return out
    if isinstance(v, list):
        return [normalize(x, volatile) for x in v]
    if isinstance(v, str):
        s = v.replace(REF, "{URL}").replace(RX, "{URL}")
        s = TOKEN_RE.sub("token=<jwt>", s)
        s = re.sub(r"request[_ ]id: [^)]*\)", "request id)", s)
        return s
    return v


def diff(a, b, path="", out=None):
    out = [] if out is None else out
    if len(out) > 8:
        return out
    if type(a) != type(b):
        out.append(f"{path}: {json.dumps(a)[:160]} != {json.dumps(b)[:160]}")
    elif isinstance(a, dict):
        if list(a.keys()) != list(b.keys()):
            out.append(f"{path} keys: {list(a.keys())} != {list(b.keys())}")
        for k in a:
            if k in b:
                diff(a[k], b[k], f"{path}.{k}", out)
    elif isinstance(a, list):
        if len(a) != len(b):
            out.append(f"{path} len {len(a)} != {len(b)}: {json.dumps(a)[:200]} vs {json.dumps(b)[:200]}")
        for i, (x, y) in enumerate(zip(a, b)):
            diff(x, y, f"{path}[{i}]", out)
    elif a != b:
        out.append(f"{path}: {json.dumps(a)[:200]} != {json.dumps(b)[:200]}")
    return out


results = []


def check(name, method, path, key=ADMIN, body=None, raw=None, ctype=None, volatile=False, mask=None):
    if ONLY and ONLY not in name:
        return None
    r = call(REF, method, path, key, body, raw, ctype)
    x = call(RX, method, path, key, body, raw, ctype)
    a = (r[0], normalize(r[1], volatile))
    b = (x[0], normalize(x[1], volatile))
    if a[0] == 500 and b[0] == 500:
        # Unexpected errors carry exception class names (Pterodactyl) or a request id (Ribbon).
        a, b = (500, None), (500, None)
    if mask:
        a = (a[0], mask(a[1]))
        b = (b[0], mask(b[1]))
    problems = []
    if a[0] != b[0]:
        problems.append(f"status {a[0]} != {b[0]}")
    problems += diff(a[1], b[1])
    results.append((name, not problems, problems, a, b))
    if VERBOSE or problems:
        print(("PASS " if not problems else "FAIL ") + name)
        for p in problems:
            print("     " + p)
        if problems and VERBOSE:
            print("     ref:", json.dumps(a)[:600])
            print("     rx: ", json.dumps(b)[:600])
    return r


def run(ssh):
    S = "/servers/6e6e6e60"
    OFF = "/servers/6e6e6e61"
    # ---- auth and listing
    check("no auth", "GET", "/", key=None)
    check("app key refused", "GET", "/", key=APP)
    check("app key on server", "GET", S, key=APP)
    check("app key on missing server", "GET", "/servers/zzzzzzzz", key=APP)
    check("bad key", "GET", "/", key="ptlc_nopenopenope" + "x" * 31)
    check("dave ip allowed", "GET", "/account", key=DAVE)
    check("permissions", "GET", "/permissions")
    check("list admin (own)", "GET", "/")
    check("list admin-all", "GET", "/?type=admin-all&include=egg,subusers")
    check("list admin", "GET", "/?type=admin&per_page=2&page=2")
    check("list bob", "GET", "/?include=egg,subusers", key=BOB)
    check("list bob owner", "GET", "/?type=owner", key=BOB)
    check("list carol", "GET", "/?include=subusers,egg", key=CAROL)
    check("list carol admin", "GET", "/?type=admin", key=CAROL)
    check("list dave", "GET", "/", key=DAVE)
    check("list bob per_page 2", "GET", "/?per_page=2&type=owner", key=BOB)
    check("list bob page 3", "GET", "/?per_page=2&page=3&type=owner", key=BOB)
    check("list bob per_page junk", "GET", "/?per_page=abc", key=BOB)
    check("list filter name", "GET", "/?filter[name]=ALPHA", key=BOB)
    check("list filter multi", "GET", "/?filter[name]=alpha,offline", key=BOB)
    check("list filter uuid", "GET", "/?filter[uuid]=6e6e6e6e-0000-4000-8000-00000000006", key=BOB)
    check("list filter external", "GET", "/?filter[external_id]=ext", key=BOB)
    check("list filter star name", "GET", "/?filter[*]=moving", key=BOB)
    check("list filter star short", "GET", "/?filter[*]=6e6e6e62", key=BOB)
    check("list filter star ip", "GET", "/?filter[*]=10.9.0.1", key=BOB)
    check("list filter star ip:port", "GET", "/?filter[*]=10.9.0.1:3100", key=BOB)
    check("list filter star port", "GET", "/?filter[*]=:30600", key=BOB)
    check("list filter bad", "GET", "/?filter[nope]=x", key=BOB)
    check("list includes unknown", "GET", "/?include=nope,egg", key=BOB)

    # ---- account
    check("account", "GET", "/account")
    check("account bob", "GET", "/account", key=BOB)
    check("account activity bob", "GET", "/account/activity?include=actor", key=BOB)
    check("account activity sort", "GET", "/account/activity?sort=-timestamp", key=BOB)
    check("account activity bad sort", "GET", "/account/activity?sort=id", key=BOB)
    check("account activity filter", "GET", "/account/activity?filter[event]=API", key=BOB)
    check("account activity bad filter", "GET", "/account/activity?filter[ip]=1", key=BOB)
    check("api keys", "GET", "/account/api-keys", key=BOB, volatile=True)
    check("api key bad", "POST", "/account/api-keys", key=BOB, body={"allowed_ips": ["nope", "10.0.0.0/8", 5]})
    check("api key no desc", "POST", "/account/api-keys", key=BOB, body={})
    check("api key long desc", "POST", "/account/api-keys", key=BOB, body={"description": "x" * 501})
    check("api key ips not array", "POST", "/account/api-keys", key=BOB, body={"description": "a", "allowed_ips": "1.2.3.4"})
    check("api key create", "POST", "/account/api-keys", key=BOB, body={"description": "made", "allowed_ips": ["127.0.0.1", "10.0.0.0/24"]}, volatile=True)
    check("api keys after", "GET", "/account/api-keys", key=BOB, volatile=True)
    check("api key delete missing", "DELETE", "/account/api-keys/ptlc_nope", key=BOB)
    check("api key delete app key", "DELETE", f"/account/api-keys/{APP[:16]}", key=ADMIN)
    check("api key delete", "DELETE", f"/account/api-keys/{DAVE[:16]}", key=DAVE)
    check("ssh keys", "GET", "/account/ssh-keys", key=BOB)
    check("ssh key missing", "POST", "/account/ssh-keys", key=BOB, body={})
    check("ssh key junk", "POST", "/account/ssh-keys", key=BOB, body={"name": "x", "public_key": "hello"})
    check("ssh key bad base64", "POST", "/account/ssh-keys", key=BOB, body={"name": "x", "public_key": "ssh-rsa AAAA!!"})
    check("ssh key dup", "POST", "/account/ssh-keys", key=BOB, body={"name": "x", "public_key": ssh["ed"]})
    check("ssh key small rsa", "POST", "/account/ssh-keys", key=BOB, body={"name": "x", "public_key": ssh["small"]})
    check("ssh key dsa", "POST", "/account/ssh-keys", key=BOB, body={"name": "x", "public_key": ssh["dsa"]})
    check("ssh key rsa", "POST", "/account/ssh-keys", key=BOB, body={"name": "rsa", "public_key": ssh["rsa"]}, volatile=True)
    check("ssh key ec", "POST", "/account/ssh-keys", key=BOB, body={"name": "ec", "public_key": ssh["ec"]}, volatile=True)
    check("ssh key pem", "POST", "/account/ssh-keys", key=BOB, body={"name": "pem", "public_key": ssh["rsapem"]}, volatile=True)
    check("ssh keys after", "GET", "/account/ssh-keys", key=BOB, volatile=True)
    check("ssh key remove no fp", "POST", "/account/ssh-keys/remove", key=BOB, body={})
    check("ssh key remove unknown", "POST", "/account/ssh-keys/remove", key=BOB, body={"fingerprint": "nope"})
    check("ssh key remove", "POST", "/account/ssh-keys/remove", key=BOB, body={"fingerprint": ssh["ec_fp"]})
    check("email wrong password", "PUT", "/account/email", key=ERIN, body={"email": "erin2@example.com", "password": "nope"})
    check("email invalid", "PUT", "/account/email", key=ERIN, body={"email": "not-an-email", "password": "Password123"})
    check("email taken", "PUT", "/account/email", key=ERIN, body={"email": "BOB@example.com", "password": "Password123"})
    check("email same", "PUT", "/account/email", key=ERIN, body={"email": "erin@example.com", "password": "Password123"})
    check("email change", "PUT", "/account/email", key=ERIN, body={"email": "erin2@example.com", "password": "Password123"})
    check("password wrong", "PUT", "/account/password", key=ERIN, body={"current_password": "x", "password": "NewPassword1", "password_confirmation": "NewPassword1"})
    check("password unconfirmed", "PUT", "/account/password", key=ERIN, body={"current_password": "Password123", "password": "NewPassword1"})
    check("password short", "PUT", "/account/password", key=ERIN, body={"current_password": "Password123", "password": "short", "password_confirmation": "short"})
    check("password change", "PUT", "/account/password", key=ERIN, body={"current_password": "Password123", "password": "NewPassword1", "password_confirmation": "NewPassword1"})
    check("2fa setup", "GET", "/account/two-factor", key=ERIN, volatile=True)
    check("2fa enable bad", "POST", "/account/two-factor", key=ERIN, body={"code": "12345"})
    check("2fa enable wrong password", "POST", "/account/two-factor", key=ERIN, body={"code": "123456", "password": "Password123"})
    check("2fa enable wrong code", "POST", "/account/two-factor", key=ERIN, body={"code": "000000", "password": "NewPassword1"})
    check("2fa disable wrong", "POST", "/account/two-factor/disable", key=ERIN, body={"password": "nope"})
    check("2fa disable", "POST", "/account/two-factor/disable", key=ERIN, body={"password": "NewPassword1"})
    check("account activity erin", "GET", "/account/activity", key=ERIN, volatile=True)

    # ---- server access
    check("server view admin", "GET", S)
    check("server view admin include", "GET", S + "?include=egg,subusers")
    check("server view bob", "GET", S, key=BOB)
    check("server view carol", "GET", S + "?include=subusers,egg", key=CAROL)
    check("server view carol limited", "GET", OFF + "?include=subusers", key=CAROL)
    check("server view dave", "GET", S, key=DAVE)
    check("server view uuid", "GET", "/servers/6e6e6e6e-0000-4000-8000-000000000060", key=BOB)
    check("server view missing", "GET", "/servers/nothere1", key=BOB)
    check("server view suspended", "GET", "/servers/6e6e6e62", key=BOB)
    check("server suspended other", "GET", "/servers/6e6e6e62/startup", key=BOB)
    check("server suspended resources", "GET", "/servers/6e6e6e62/resources", key=BOB)
    check("server installing", "GET", "/servers/6e6e6e63/startup", key=BOB)
    check("server installing ws bob", "GET", "/servers/6e6e6e63/websocket", key=BOB)
    check("server maintenance view", "GET", "/servers/6e6e6e64", key=BOB)
    check("server maintenance", "GET", "/servers/6e6e6e64/startup", key=BOB)
    check("server transferring", "GET", "/servers/6e6e6e65/startup", key=BOB)
    check("server transferring view", "GET", "/servers/6e6e6e65", key=BOB)
    check("server transferring ws bob", "GET", "/servers/6e6e6e65/websocket", key=BOB)
    check("server reinstall_failed view", "GET", "/servers/6e6e6e66")
    check("server dave subuser of 66", "GET", "/servers/6e6e6e66", key=DAVE)

    # ---- websocket & signed urls
    ws_mask = lambda v: v
    check("websocket admin", "GET", S + "/websocket")
    check("websocket bob", "GET", S + "/websocket", key=BOB)
    check("websocket carol", "GET", S + "/websocket", key=CAROL)
    check("websocket dave 66", "GET", "/servers/6e6e6e66/websocket", key=DAVE)
    check("upload url", "GET", S + "/files/upload", key=BOB)
    check("upload url carol", "GET", S + "/files/upload", key=CAROL)
    check("download url", "GET", S + "/files/download?file=%2Fa%20b.txt", key=BOB)
    check("download url missing", "GET", S + "/files/download", key=BOB)
    check("download url carol", "GET", S + "/files/download?file=a", key=CAROL)

    # ---- daemon calls against an offline node
    check("resources offline", "GET", OFF + "/resources", key=BOB)
    check("command missing", "POST", OFF + "/command", key=BOB, body={})
    check("command offline", "POST", OFF + "/command", key=BOB, body={"command": "say hi"})
    check("command carol perm", "POST", OFF + "/command", key=CAROL, body={"command": "say hi"})
    check("power invalid", "POST", OFF + "/power", key=BOB, body={"signal": "explode"})
    check("power missing", "POST", OFF + "/power", key=BOB, body={})
    check("power offline", "POST", OFF + "/power", key=BOB, body={"signal": "start"})
    check("power carol", "POST", S + "/power", key=CAROL, body={"signal": "start"})
    check("files list offline", "GET", OFF + "/files/list?directory=/", key=BOB)
    check("files list carol perms", "GET", OFF + "/files/list", key=CAROL)
    check("files contents missing", "GET", OFF + "/files/contents", key=BOB)
    check("files contents offline", "GET", OFF + "/files/contents?file=/x", key=BOB)
    check("files write missing", "POST", OFF + "/files/write", key=BOB, raw=b"hello", ctype="text/plain")
    check("files write offline", "POST", OFF + "/files/write?file=/x.txt", key=BOB, raw=b"hello", ctype="text/plain")
    check("files rename bad", "PUT", OFF + "/files/rename", key=BOB, body={"files": [{"from": "a"}]})
    check("files rename offline", "PUT", OFF + "/files/rename", key=BOB, body={"root": "/", "files": [{"from": "a", "to": "b"}]})
    check("files copy bad", "POST", OFF + "/files/copy", key=BOB, body={})
    check("files copy offline", "POST", OFF + "/files/copy", key=BOB, body={"location": "/a"})
    check("files compress bad", "POST", OFF + "/files/compress", key=BOB, body={"files": "a"})
    check("files compress offline", "POST", OFF + "/files/compress", key=BOB, body={"files": ["a"]})
    check("files decompress bad", "POST", OFF + "/files/decompress", key=BOB, body={})
    check("files decompress offline", "POST", OFF + "/files/decompress", key=BOB, body={"file": "a.zip"})
    check("files delete bad", "POST", OFF + "/files/delete", key=BOB, body={"files": ["a"]})
    check("files delete offline", "POST", OFF + "/files/delete", key=BOB, body={"root": "/", "files": ["a"]})
    check("files mkdir bad", "POST", OFF + "/files/create-folder", key=BOB, body={})
    check("files mkdir offline", "POST", OFF + "/files/create-folder", key=BOB, body={"name": "n", "root": "/"})
    check("files chmod bad", "POST", OFF + "/files/chmod", key=BOB, body={"root": "/", "files": [{"file": "a", "mode": "x"}]})
    check("files chmod offline", "POST", OFF + "/files/chmod", key=BOB, body={"root": "/", "files": [{"file": "a", "mode": "644"}]})
    check("files pull bad", "POST", OFF + "/files/pull", key=BOB, body={"url": "notaurl", "use_header": "x"})
    check("files pull offline", "POST", OFF + "/files/pull", key=BOB, body={"url": "https://example.com/a.jar", "directory": "/plugins", "foreground": True})
    check("files form body", "POST", OFF + "/files/create-folder", key=BOB, raw=b"name=n&root=%2F", ctype="application/x-www-form-urlencoded")
    check("bad json", "POST", OFF + "/files/create-folder", key=BOB, raw=b"{nope", ctype="application/json")
    check("settings reinstall offline", "POST", OFF + "/settings/reinstall", key=BOB)
    check("server view after reinstall fail", "GET", OFF, key=BOB)

    # ---- startup & settings
    check("startup", "GET", S + "/startup", key=BOB)
    check("startup offline egg", "GET", OFF + "/startup", key=BOB)
    check("startup carol", "GET", S + "/startup", key=CAROL)
    check("startup var missing", "PUT", S + "/startup/variable", key=BOB, body={})
    check("startup var unknown", "PUT", S + "/startup/variable", key=BOB, body={"key": "NOPE", "value": "x"})
    check("startup var hidden", "PUT", S + "/startup/variable", key=BOB, body={"key": "SECRET", "value": "x"})
    check("startup var readonly", "PUT", S + "/startup/variable", key=BOB, body={"key": "READONLY", "value": "x"})
    check("startup var invalid", "PUT", S + "/startup/variable", key=BOB, body={"key": "GREETING", "value": "x" * 30})
    check("startup var no value", "PUT", S + "/startup/variable", key=BOB, body={"key": "GREETING"})
    check("startup var update", "PUT", S + "/startup/variable", key=BOB, body={"key": "GREETING", "value": "  howdy  "})
    check("startup var same", "PUT", S + "/startup/variable", key=BOB, body={"key": "GREETING", "value": "howdy"})
    check("startup var number bad", "PUT", S + "/startup/variable", key=BOB, body={"key": "NUMBER", "value": "11"})
    check("startup var number new", "PUT", S + "/startup/variable", key=BOB, body={"key": "NUMBER", "value": 7})
    check("startup after", "GET", S + "/startup", key=BOB)
    check("rename bad", "POST", S + "/settings/rename", key=BOB, body={"name": "x" * 200})
    check("rename carol", "POST", S + "/settings/rename", key=CAROL, body={"name": "x"})
    check("rename", "POST", S + "/settings/rename", key=BOB, body={"name": "Bob Alpha 2", "description": "new desc"})
    check("rename keep desc", "POST", S + "/settings/rename", key=BOB, body={"name": "Bob Alpha 2"})
    check("rename null desc", "POST", S + "/settings/rename", key=BOB, body={"name": "Bob Alpha 3", "description": None})
    check("docker image bad", "PUT", OFF + "/settings/docker-image", key=BOB, body={"docker_image": "nope:1"})
    check("docker image", "PUT", OFF + "/settings/docker-image", key=BOB, body={"docker_image": "ghcr.io/pterodactyl/yolks:java_21"})
    check("docker image admin set", "PUT", "/servers/6e6e6e66/settings/docker-image", body={"docker_image": "custom/image:1"})
    check("server view after settings", "GET", OFF, key=BOB)

    # ---- databases
    check("databases", "GET", S + "/databases", key=BOB)
    check("databases password", "GET", S + "/databases?include=password", key=BOB)
    check("databases carol", "GET", S + "/databases", key=CAROL)
    check("database create bad", "POST", S + "/databases", key=BOB, body={"database": "a!", "remote": "bad remote"})
    check("database create unlimited", "POST", OFF + "/databases", key=BOB, body={"database": "abc", "remote": "%"})
    check("database create", "POST", S + "/databases", key=BOB, body={"database": "made_db", "remote": "%"}, volatile=True)
    check("database create limit", "POST", S + "/databases", key=BOB, body={"database": "another", "remote": "%"})
    check("database create throttled", "POST", S + "/databases", key=BOB, body={"database": "third", "remote": "%"})
    check("database rotate missing", "POST", S + "/databases/zzzzzzzz/rotate-password", key=BOB)
    check("database rotate other server", "POST", OFF + "/databases/60/rotate-password", key=BOB)
    check("database rotate", "POST", S + "/databases/60/rotate-password", key=BOB, volatile=True, mask=lambda v: v)
    check("databases after", "GET", S + "/databases", key=BOB, volatile=True)
    check("database delete", "DELETE", S + "/databases/60", key=BOB)

    # ---- network
    check("allocations", "GET", S + "/network/allocations", key=BOB)
    check("allocations carol", "GET", S + "/network/allocations", key=CAROL)
    check("allocation notes bad", "POST", S + "/network/allocations/601", key=BOB, body={})
    check("allocation notes", "POST", S + "/network/allocations/601", key=BOB, body={"notes": "game port"})
    check("allocation notes same", "POST", S + "/network/allocations/601", key=BOB, body={"notes": "game port"})
    check("allocation notes other server", "POST", S + "/network/allocations/610", key=BOB, body={"notes": "x"})
    check("allocation primary", "POST", S + "/network/allocations/601/primary", key=BOB)
    check("allocation delete primary", "DELETE", S + "/network/allocations/601", key=BOB)
    check("allocation delete no limit", "DELETE", OFF + "/network/allocations/616", key=BOB)
    check("allocation delete", "DELETE", S + "/network/allocations/600", key=BOB)
    check("allocation create disabled", "POST", S + "/network/allocations", key=BOB)
    check("allocation create no limit", "POST", OFF + "/network/allocations", key=BOB)
    check("allocation create throttled", "POST", S + "/network/allocations", key=BOB)
    check("allocations after", "GET", S + "/network/allocations", key=BOB)

    # ---- schedules
    check("schedules", "GET", S + "/schedules", key=BOB)
    check("schedules carol", "GET", S + "/schedules", key=CAROL)
    check("schedule view", "GET", S + "/schedules/60", key=BOB)
    check("schedule view other server", "GET", S + "/schedules/61", key=BOB)
    check("schedule view missing", "GET", S + "/schedules/999", key=BOB)
    check("schedule create bad", "POST", S + "/schedules", key=BOB, body={"name": "", "is_active": None})
    check("schedule create bad cron", "POST", S + "/schedules", key=BOB, body={"name": "x", "minute": "99", "hour": "*", "day_of_month": "*", "month": "*", "day_of_week": "*", "is_active": True})
    check("schedule create", "POST", S + "/schedules", key=BOB, body={"name": "Hourly", "minute": "0", "hour": "*", "day_of_month": "*", "month": "*", "day_of_week": "*", "is_active": True, "only_when_online": False}, volatile=True)
    check("schedule create throttled", "POST", S + "/schedules", key=BOB, body={"name": "Hourly", "minute": "0", "hour": "*", "day_of_month": "*", "month": "*", "day_of_week": "*"})
    check("schedule update", "POST", S + "/schedules/60", key=BOB, body={"name": "Nightly 2", "minute": "30", "hour": "4", "day_of_month": "*", "month": "*", "day_of_week": "1-5", "is_active": False, "only_when_online": True}, volatile=True)
    check("schedule update carol", "POST", S + "/schedules/60", key=CAROL, body={"name": "x"})
    check("task create bad", "POST", S + "/schedules/60/tasks", key=BOB, body={"action": "power", "payload": "explode", "time_offset": 1000})
    check("task create backup no payload", "POST", S + "/schedules/60/tasks", key=BOB, body={"action": "backup", "time_offset": 0}, volatile=True)
    check("task create first", "POST", S + "/schedules/60/tasks", key=BOB, body={"action": "command", "payload": "say first", "time_offset": "10", "sequence_id": 1, "continue_on_failure": True}, volatile=True)
    check("task create backup forbidden", "POST", OFF + "/schedules/61/tasks", key=BOB, body={"action": "backup", "time_offset": 0})
    check("task update", "POST", S + "/schedules/60/tasks/600", key=BOB, body={"action": "command", "payload": "say moved", "time_offset": 3, "sequence_id": 4}, volatile=True)
    check("task update wrong schedule", "POST", OFF + "/schedules/61/tasks/600", key=BOB, body={"action": "command", "payload": "x", "time_offset": 0})
    check("schedule after tasks", "GET", S + "/schedules/60", key=BOB, volatile=True)
    check("task delete", "DELETE", S + "/schedules/60/tasks/601", key=BOB)
    check("schedule after delete", "GET", S + "/schedules/60", key=BOB, volatile=True)
    check("schedule execute no tasks", "POST", OFF + "/schedules/61/execute", key=BOB)
    check("schedule execute offline", "POST", S + "/schedules/60/execute", key=BOB)
    check("schedule after execute", "GET", S + "/schedules/60", key=BOB, volatile=True)
    check("schedule delete", "DELETE", OFF + "/schedules/61", key=BOB)
    check("schedules after", "GET", OFF + "/schedules", key=BOB)

    # ---- subusers
    check("subusers", "GET", S + "/users", key=BOB)
    check("subusers carol", "GET", S + "/users", key=CAROL)
    check("subuser view", "GET", S + "/users/0c0c0c0c-0000-4000-8000-000000000061", key=BOB)
    check("subuser view self", "GET", S + "/users/0c0c0c0c-0000-4000-8000-000000000061", key=CAROL)
    check("subuser view missing", "GET", S + "/users/0c0c0c0c-0000-4000-8000-000000000062", key=BOB)
    check("subuser create bad", "POST", S + "/users", key=BOB, body={"email": "nope"})
    check("subuser create owner", "POST", S + "/users", key=BOB, body={"email": "bob@example.com", "permissions": ["file.read"]})
    check("subuser create exists", "POST", S + "/users", key=BOB, body={"email": "carol@example.com", "permissions": ["file.read"]})
    check("subuser create escalate", "POST", S + "/users", key=CAROL, body={"email": "dave@example.com", "permissions": ["file.delete"]})
    check("subuser create existing user", "POST", S + "/users", key=BOB, body={"email": "dave@example.com", "permissions": ["file.read", "bogus", "file.read", "control.start"]})
    check("subuser create new user", "POST", S + "/users", key=CAROL, body={"email": "new.person+x@example.org", "permissions": ["file.read"]}, volatile=True)
    check("subuser update self", "POST", S + "/users/0c0c0c0c-0000-4000-8000-000000000061", key=CAROL, body={"permissions": []})
    check("subuser update", "POST", S + "/users/0c0c0c0c-0000-4000-8000-000000000062", key=BOB, body={"permissions": ["control.console", "file.read"]})
    check("subuser update same", "POST", S + "/users/0c0c0c0c-0000-4000-8000-000000000062", key=BOB, body={"permissions": ["file.read", "control.console", "websocket.connect"]})
    check("subuser update bad", "POST", S + "/users/0c0c0c0c-0000-4000-8000-000000000062", key=BOB, body={"permissions": "x"})
    check("subusers after", "GET", S + "/users", key=BOB, volatile=True)
    check("subuser delete carol perm", "DELETE", S + "/users/0c0c0c0c-0000-4000-8000-000000000062", key=CAROL)
    check("subuser delete", "DELETE", S + "/users/0c0c0c0c-0000-4000-8000-000000000062", key=BOB)

    # ---- backups
    check("backups", "GET", S + "/backups", key=BOB)
    check("backups offline", "GET", OFF + "/backups?per_page=2&page=2", key=BOB)
    check("backups carol", "GET", S + "/backups", key=CAROL)
    check("backups dave", "GET", "/servers/6e6e6e66/backups", key=DAVE)
    check("backup view", "GET", S + "/backups/bbbbbbbb-0000-4000-8000-000000000600", key=BOB)
    check("backup view other", "GET", S + "/backups/bbbbbbbb-0000-4000-8000-000000000603", key=BOB)
    check("backup view deleted", "GET", OFF + "/backups/bbbbbbbb-0000-4000-8000-000000000605", key=BOB)
    check("backup download", "GET", S + "/backups/bbbbbbbb-0000-4000-8000-000000000600/download", key=BOB)
    check("backup download disk", "GET", OFF + "/backups/bbbbbbbb-0000-4000-8000-000000000604/download", key=BOB)
    check("backup download carol", "GET", S + "/backups/bbbbbbbb-0000-4000-8000-000000000600/download", key=CAROL)
    check("backup create bad", "POST", S + "/backups", key=BOB, body={"name": "x" * 200, "is_locked": "x"})
    check("backup create limit", "POST", S + "/backups", key=BOB, body={"name": "third"})
    check("backup create zero", "POST", OFF + "/backups", key=BOB, body={})
    check("backup lock", "POST", S + "/backups/bbbbbbbb-0000-4000-8000-000000000600/lock", key=BOB)
    check("backup unlock", "POST", S + "/backups/bbbbbbbb-0000-4000-8000-000000000601/lock", key=BOB)
    check("backup lock carol", "POST", S + "/backups/bbbbbbbb-0000-4000-8000-000000000600/lock", key=CAROL)
    check("backup delete locked", "DELETE", S + "/backups/bbbbbbbb-0000-4000-8000-000000000600", key=BOB)
    check("backup delete offline", "DELETE", OFF + "/backups/bbbbbbbb-0000-4000-8000-000000000603", key=BOB)
    check("backup restore bad", "POST", OFF + "/backups/bbbbbbbb-0000-4000-8000-000000000603/restore", key=BOB, body={})
    check("backup restore failed", "POST", OFF + "/backups/bbbbbbbb-0000-4000-8000-000000000602/restore", key=BOB, body={"truncate": True})
    check("backup restore running", "POST", OFF + "/backups/bbbbbbbb-0000-4000-8000-000000000607/restore", key=BOB, body={"truncate": "1"})
    check("backup restore state", "POST", "/servers/6e6e6e66/backups/bbbbbbbb-0000-4000-8000-000000000606/restore", body={"truncate": False})
    check("backup restore throttled", "POST", OFF + "/backups/bbbbbbbb-0000-4000-8000-000000000603/restore", key=BOB, body={"truncate": False})
    check("backups after", "GET", S + "/backups", key=BOB)

    # ---- activity (last: it shows everything logged above)
    check("server activity", "GET", S + "/activity?include=actor&per_page=100", key=BOB, volatile=True)
    check("server activity carol", "GET", S + "/activity?per_page=5&page=2", key=CAROL, volatile=True)
    check("server activity sorted", "GET", S + "/activity?sort=-timestamp&filter[event]=file", key=BOB, volatile=True)
    check("server activity dave", "GET", "/servers/6e6e6e66/activity", key=DAVE)
    check("offline activity", "GET", OFF + "/activity?per_page=100", key=BOB, volatile=True)
    check("account activity bob final", "GET", "/account/activity?per_page=100", key=BOB, volatile=True)
    check("account activity carol final", "GET", "/account/activity?per_page=100", key=CAROL, volatile=True)
    check("server list final", "GET", "/?include=egg,subusers&type=admin-all", volatile=True)


def main():
    ssh = clone()
    run(ssh)
    ok = sum(1 for r in results if r[1])
    print(f"\n{ok}/{len(results)} passed")
    for name, passed, problems, _, _ in results:
        if not passed:
            print(f"  FAIL {name}: {problems[0] if problems else ''}")
    sys.exit(0 if ok == len(results) else 1)


if __name__ == "__main__":
    main()
