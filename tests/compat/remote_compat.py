#!/usr/bin/env python3
"""Remote API (/api/remote, used by Wings/ribbon-wings) compatibility check:
Pterodactyl (reference) vs Ribbon.

Both panels run on databases cloned from the same snapshot (plus the fixtures
below) with the same APP_KEY, so the node daemon tokens are the same on both
sides. The script re-clones before running, so it is repeatable:

    REF=http://127.0.0.1:8094 RX=http://127.0.0.1:8103 python3 tests/compat/remote_compat.py

A private reference copy can be started with:
    cd /home/user/ref/ptero-live && DB_DATABASE=rx_remote_ref DB_USERNAME=root DB_PASSWORD=root \
        APP_URL=http://127.0.0.1:8094 php artisan serve --host=127.0.0.1 --port=8094

Every request goes to both panels in the same order. Status codes and JSON
bodies are compared (panel URLs replaced), and for requests that change data
the resulting rows are read back from both databases and compared too.
"""
import base64
import hashlib
import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.request

REF = os.environ.get("REF", "http://127.0.0.1:8094")
RX = os.environ.get("RX", "http://127.0.0.1:8103")
SRC_DB = os.environ.get("SRC_DB", "panel")
REF_DB = os.environ.get("REF_DB", "rx_remote_ref")
RX_DB = os.environ.get("RX_DB", "rx_remote")
ENV_FILE = os.environ.get("REF_ENV", "/home/user/ref/ptero-live/.env")
ONLY = os.environ.get("ONLY")
VERBOSE = os.environ.get("VERBOSE")

T = "'2026-12-01 10:00:00'"
# admin's bcrypt hash for "Password123" in the reference database.
PW_HASH = "$2y$10$MFYnY6KoYieM2y/Fl231.uuFKNDJVDamcG4KQwjU9GcGCU.dDri42"


def mariadb(db, sql, capture=False):
    r = subprocess.run(
        ["docker", "exec", "-i", "ptero-db", "mariadb", "-uroot", "-proot", "--batch", "--raw", db],
        input=sql.encode(), check=True, capture_output=capture,
    )
    return r.stdout.decode() if capture else None


def query(db, sql):
    out = mariadb(db, sql, capture=True)
    lines = [l for l in out.split("\n") if l]
    if not lines:
        return []
    cols = lines[0].split("\t")
    return [dict(zip(cols, l.split("\t"))) for l in lines[1:]]


def php(code, *args):
    return subprocess.run(["php", "-r", code, *args], capture_output=True, check=True).stdout.decode()


def decrypt(value):
    code = r'''
$env = file_get_contents($argv[1]);
preg_match('/^APP_KEY=base64:(.*)$/m', $env, $m);
$key = base64_decode(trim($m[1]));
$p = json_decode(base64_decode($argv[2]), true);
echo unserialize(openssl_decrypt($p['value'], 'AES-256-CBC', $key, 0, base64_decode($p['iv'])));'''
    return php(code, ENV_FILE, value)


# ---------------------------------------------------------------- keys

def ssh_string(b):
    return len(b).to_bytes(4, "big") + b


def mpint(n):
    b = n.to_bytes((n.bit_length() + 8) // 8, "big")
    return ssh_string(b)


def make_rsa_key(seed):
    # A syntactically valid ssh-rsa public key (the modulus need not be a
    # real RSA modulus for fingerprinting).
    h = b""
    i = 0
    while len(h) < 256:
        h += hashlib.sha512(f"{seed}-{i}".encode()).digest()
        i += 1
    n = int.from_bytes(h[:256], "big") | (1 << 2047) | 1
    blob = ssh_string(b"ssh-rsa") + mpint(65537) + mpint(n)
    line = "ssh-rsa " + base64.b64encode(blob).decode() + " test@" + seed
    fp = base64.b64encode(hashlib.sha256(blob).digest()).decode().rstrip("=")
    return line, fp


KEY_OWNER, FP_OWNER = make_rsa_key("owner1")
KEY_OTHER, _ = make_rsa_key("unknown")

# ---------------------------------------------------------------- fixtures

U = {  # uuids
    "s1": "11111111-0000-4000-8000-000000000001",
    "s2": "11111111-0000-4000-8000-000000000002",
    "s3": "11111111-0000-4000-8000-000000000003",
    "s4": "11111111-0000-4000-8000-000000000004",
    "s5": "11111111-0000-4000-8000-000000000005",
    "s6": "11111111-0000-4000-8000-000000000006",
    "s7": "11111111-0000-4000-8000-000000000007",
    "s8": "11111111-0000-4000-8000-000000000008",
    "s9": "11111111-0000-4000-8000-000000000009",
    "b1": "bbbbbbbb-0000-4000-8000-000000000001",
    "b2": "bbbbbbbb-0000-4000-8000-000000000002",
    "b3": "bbbbbbbb-0000-4000-8000-000000000003",
    "b4": "bbbbbbbb-0000-4000-8000-000000000004",
    "b5": "bbbbbbbb-0000-4000-8000-000000000005",
}

EGG17_FILES = {
    "server.properties": {
        "parser": "properties",
        "find": {
            "server-ip": "0.0.0.0",
            "server-port": "{{server.build.default.port}}",
            "query.port": "{{server.build.env.SERVER_PORT}}",
            "memory": "{{env.SERVER_MEMORY}} MB / {{server.build.memory}} / {{env.SERVER_MEMORY}}",
            "my-var": "{{env.MY_VAR}}-{{server.build.env.MY_VAR}}",
            "threads": "[{{server.build.threads}}]",
            "oom": "x{{server.build.oom_disabled}}y",
            "missing": "{{server.build.nope.nope}}|{{env.NOPE}}|{{other.thing}}",
            "iface": "{{config.docker.interface}} {{config.docker.network.name}}",
            "number": 25565,
            "flag": True,
            "nothing": None,
        },
    },
    "config.yml": {
        "parser": "yaml",
        "find": {
            "listeners[0].query_enabled": True,
            "listeners[0].host": "0.0.0.0:{{server.build.default.port}}",
            "servers.*.address": {"127.0.0.1": "{{config.docker.interface}}", "localhost": "{{config.docker.interface}}", "25565": "{{env.SERVER_IP}}"},
            "nested": {"a": {"b": "{{server.build.default.ip}}"}, "list": ["{{server.build.memory}}", 3]},
        },
    },
    "extra.json": {"file": "renamed.json", "parser": "json", "find": {"x": "{{server.uuid}}"}, "replace": "keep?"},
    "broken.txt": "not an object",
    "nofind.ini": {"parser": "ini"},
    "list.yml": {"parser": "yaml", "find": ["a", "{{server.build.default.port}}"]},
}


def fixtures_sql():
    files17 = json.dumps(EGG17_FILES).replace("\\", "\\\\").replace("'", "\\'")
    startup17 = json.dumps({"done": [")! For help, type ", "Done ("], "strip_ansi": True})
    return f"""
SET FOREIGN_KEY_CHECKS=1;
INSERT INTO users (id, uuid, username, email, name_first, name_last, password, language, root_admin, use_totp, gravatar, created_at, updated_at) VALUES
  (2, '22222222-0000-4000-8000-000000000002', 'owner1', 'owner1@example.com', 'Owner', 'One', '{PW_HASH}', 'en', 0, 0, 1, {T}, {T}),
  (3, '22222222-0000-4000-8000-000000000003', 'sub1', 'sub1@example.com', 'Sub', 'One', '{PW_HASH}', 'en', 0, 0, 1, {T}, {T}),
  (4, '22222222-0000-4000-8000-000000000004', 'nosftp', 'nosftp@example.com', 'No', 'Sftp', '{PW_HASH}', 'en', 0, 0, 1, {T}, {T}),
  (5, '22222222-0000-4000-8000-000000000005', 'dotted.user', 'dotted@example.com', 'Dot', 'Ted', '{PW_HASH}', 'en', 0, 0, 1, {T}, {T}),
  (6, '22222222-0000-4000-8000-000000000006', 'thrott', 'thrott@example.com', 'Thr', 'Ott', '{PW_HASH}', 'en', 0, 0, 1, {T}, {T});
INSERT INTO user_ssh_keys (user_id, name, fingerprint, public_key, created_at, updated_at) VALUES
  (2, 'laptop', '{FP_OWNER}', '-----BEGIN PUBLIC KEY-----\\nfixture\\n-----END PUBLIC KEY-----', {T}, {T});
INSERT INTO allocations (id, node_id, ip, ip_alias, port, server_id, notes, created_at, updated_at) VALUES
  (100, 1, '127.0.0.1', NULL, 26000, NULL, NULL, {T}, {T}),
  (101, 1, '127.0.0.1', NULL, 26001, NULL, NULL, {T}, {T}),
  (102, 1, '10.0.0.5', 'ten', 26002, NULL, NULL, {T}, {T}),
  (103, 1, '127.0.0.1', NULL, 26003, NULL, NULL, {T}, {T}),
  (104, 1, '127.0.0.1', NULL, 26004, NULL, NULL, {T}, {T}),
  (105, 2, '127.0.0.1', NULL, 26005, NULL, NULL, {T}, {T}),
  (106, 1, '127.0.0.1', NULL, 26006, NULL, NULL, {T}, {T}),
  (107, 1, '127.0.0.1', NULL, 26007, NULL, NULL, {T}, {T}),
  (108, 1, '127.0.0.1', NULL, 26008, NULL, NULL, {T}, {T}),
  (109, 1, '127.0.0.1', NULL, 26009, NULL, NULL, {T}, {T}),
  (110, 2, '127.0.0.1', NULL, 26010, NULL, NULL, {T}, {T}),
  (111, 2, '127.0.0.1', NULL, 26011, NULL, NULL, {T}, {T}),
  (112, 1, '127.0.0.1', NULL, 26012, NULL, NULL, {T}, {T}),
  (113, 2, '127.0.0.1', NULL, 26013, NULL, NULL, {T}, {T}),
  (114, 2, '127.0.0.1', NULL, 26014, NULL, NULL, {T}, {T});
INSERT INTO eggs (id, uuid, nest_id, author, name, description, features, docker_images, file_denylist, config_files, config_startup, config_logs, config_stop, config_from, startup, script_container, copy_script_from, script_entry, script_is_privileged, script_install, force_outgoing_ip, created_at, updated_at) VALUES
  (16, 'eeeeeeee-0000-4000-8000-000000000016', 1, 'fx@example.com', 'Paper Child', NULL, NULL, '{{"Java 21":"ghcr.io/pterodactyl/yolks:java_21"}}', '["child-only.txt"]', NULL, NULL, NULL, NULL, 5, 'java -jar server.jar', 'alpine:3.4', 4, 'ash', 1, NULL, 1, {T}, {T}),
  (17, 'eeeeeeee-0000-4000-8000-000000000017', 1, 'fx@example.com', 'Placeholders', NULL, '["eula"]', '{{"Alpine":"alpine:3.20"}}', NULL, '{files17}', '{startup17}', '{{}}', '^c', NULL, './run.sh', 'alpine:3.20', NULL, 'sh', 0, 'echo hi\\r\\necho there', 0, {T}, {T});
INSERT INTO egg_variables (id, egg_id, name, description, env_variable, default_value, user_viewable, user_editable, rules, created_at, updated_at) VALUES
  (900, 17, 'My var', '', 'MY_VAR', 'default-my', 1, 1, 'nullable|string', {T}, {T}),
  (901, 17, 'Startup clash', '', 'STARTUP', 'egg-startup', 1, 1, 'nullable|string', {T}, {T}),
  (902, 17, 'Empty', '', 'EMPTY_VAR', '', 1, 1, 'nullable|string', {T}, {T}),
  (903, 16, 'Child var', '', 'CHILD_VAR', 'c', 1, 1, 'nullable|string', {T}, {T});
INSERT INTO servers (id, uuid, uuidShort, node_id, name, description, status, skip_scripts, owner_id, memory, swap, disk, io, cpu, threads, oom_disabled, allocation_id, nest_id, egg_id, startup, image, allocation_limit, database_limit, backup_limit, created_at, updated_at, installed_at) VALUES
  (11, '{U["s1"]}', '11111111', 1, 'Paper one', 'A paper server', NULL, 0, 2, 2048, 0, 5000, 500, 200, NULL, 1, 100, 1, 5, 'java -Xms128M -Xmx{{{{SERVER_MEMORY}}}}M -jar {{{{SERVER_JARFILE}}}}', 'ghcr.io/pterodactyl/yolks:java_21', 3, 1, 2, {T}, {T}, {T}),
  (12, '{U["s2"]}', '11111112', 1, 'Vanilla installing', '', 'installing', 1, 1, 1024, -1, 3000, 500, 0, '0-1', 0, 103, 1, 4, 'java -jar {{{{SERVER_JARFILE}}}}', 'ghcr.io/pterodactyl/yolks:java_17', NULL, 0, 0, {T}, {T}, NULL),
  (13, '{U["s3"]}', '11111113', 2, 'Bungee suspended', 'proxy', 'suspended', 0, 2, 512, 0, 1000, 500, 0, NULL, 0, 105, 1, 1, 'java -jar {{{{SERVER_JARFILE}}}}', 'ghcr.io/pterodactyl/yolks:java_17', NULL, 0, 0, {T}, {T}, {T}),
  (14, '{U["s4"]}', '11111114', 1, 'Child egg', 'inherits', NULL, 0, 2, 1024, 0, 1000, 500, 0, NULL, 0, 104, 1, 16, 'java -jar server.jar', 'ghcr.io/pterodactyl/yolks:java_21', NULL, 0, 0, {T}, {T}, {T}),
  (15, '{U["s5"]}', '11111115', 1, 'Placeholders', 'egg 17', NULL, 0, 2, 768, 128, 1000, 600, 150, '0-1', 1, 106, 1, 17, './run.sh --port {{{{SERVER_PORT}}}}', 'alpine:3.20', 5, 0, 0, {T}, {T}, {T}),
  (16, '{U["s6"]}', '11111116', 1, 'Restoring', '', 'restoring_backup', 0, 2, 512, 0, 1000, 500, 0, NULL, 0, 107, 1, 15, 'sh', 'ribbon-wings/yolk:test', NULL, 0, 2, {T}, {T}, {T}),
  (17, '{U["s7"]}', '11111117', 1, 'Transfer ok', '', NULL, 0, 2, 512, 0, 1000, 500, 0, NULL, 0, 108, 1, 5, 'java -jar x.jar', 'ghcr.io/pterodactyl/yolks:java_21', NULL, 0, 0, {T}, {T}, {T}),
  (18, '{U["s8"]}', '11111118', 1, 'Transfer fail', '', NULL, 0, 2, 512, 0, 1000, 500, 0, NULL, 0, 109, 1, 4, 'java -jar x.jar', 'ghcr.io/pterodactyl/yolks:java_21', NULL, 0, 0, {T}, {T}, {T}),
  (19, '{U["s9"]}', '11111119', 1, 'Reinstall target', '', 'suspended', 0, 2, 512, 0, 1000, 500, 0, NULL, 0, 112, 1, 4, 'java -jar x.jar', 'ghcr.io/pterodactyl/yolks:java_21', NULL, 0, 0, {T}, {T}, {T});
UPDATE allocations SET server_id = 11 WHERE id IN (100, 101, 102);
UPDATE allocations SET server_id = 12 WHERE id = 103;
UPDATE allocations SET server_id = 14 WHERE id = 104;
UPDATE allocations SET server_id = 13 WHERE id = 105;
UPDATE allocations SET server_id = 15 WHERE id = 106;
UPDATE allocations SET server_id = 16 WHERE id = 107;
UPDATE allocations SET server_id = 17 WHERE id IN (108, 110, 111);
UPDATE allocations SET server_id = 18 WHERE id IN (109, 113, 114);
UPDATE allocations SET server_id = 19 WHERE id = 112;
INSERT INTO server_variables (server_id, variable_id, variable_value, created_at, updated_at)
  SELECT 11, id, CASE env_variable WHEN 'SERVER_JARFILE' THEN 'paper.jar' WHEN 'BUILD_NUMBER' THEN '123' ELSE default_value END, {T}, {T} FROM egg_variables WHERE egg_id = 5;
INSERT INTO server_variables (server_id, variable_id, variable_value, created_at, updated_at) VALUES (15, 900, 'server-my', {T}, {T}), (15, 902, '', {T}, {T});
INSERT INTO subusers (user_id, server_id, permissions, created_at, updated_at) VALUES
  (3, 14, '["control.console","file.sftp","file.read"]', {T}, {T}),
  (4, 14, '["control.console","file.read"]', {T}, {T}),
  (3, 13, '["file.sftp"]', {T}, {T});
INSERT INTO mounts (id, uuid, name, description, source, target, read_only, user_mountable) VALUES
  (1, 'mmmmmmmm-0000-4000-8000-000000000001', 'shared', NULL, '/srv/shared', '/shared', 1, 1),
  (2, 'mmmmmmmm-0000-4000-8000-000000000002', 'other', NULL, '/srv/other', '/other', 0, 0);
INSERT INTO mount_server (server_id, mount_id) VALUES (11, 1), (11, 2);
INSERT INTO egg_mount (egg_id, mount_id) VALUES (5, 1);
INSERT INTO mount_node (node_id, mount_id) VALUES (1, 1);
INSERT INTO server_transfers (id, server_id, successful, old_node, new_node, old_allocation, new_allocation, old_additional_allocations, new_additional_allocations, archived, created_at, updated_at) VALUES
  (1, 17, NULL, 1, 2, 108, 110, '[]', '[111]', 0, {T}, {T}),
  (2, 18, NULL, 1, 2, 109, 113, '[]', '[114]', 0, {T}, {T});
INSERT INTO backups (id, server_id, uuid, upload_id, is_successful, is_locked, name, ignored_files, disk, checksum, bytes, completed_at, created_at, updated_at) VALUES
  (1, 11, '{U["b1"]}', NULL, 0, 1, 'pending one', '[]', 'wings', NULL, 0, NULL, {T}, {T}),
  (2, 11, '{U["b2"]}', NULL, 1, 0, 'done one', '[]', 'wings', 'sha1:abc', 10, {T}, {T}, {T}),
  (3, 13, '{U["b3"]}', NULL, 0, 0, 'node two', '[]', 'wings', NULL, 0, NULL, {T}, {T}),
  (4, 16, '{U["b4"]}', NULL, 0, 1, 'restoring from', '[]', 'wings', NULL, 0, NULL, {T}, {T}),
  (5, 11, '{U["b5"]}', NULL, 0, 1, 'fails', '[]', 'wings', NULL, 0, NULL, {T}, {T});
INSERT INTO activity_logs (id, batch, event, ip, description, actor_type, actor_id, properties, timestamp) VALUES
  (90001, NULL, 'server:backup.restore-started', '127.0.0.1', NULL, 'user', 2, '{{"name":"restoring from"}}', '2026-12-01 10:05:00');
INSERT INTO activity_log_subjects (activity_log_id, subject_id, subject_type) VALUES (90001, 16, 'server'), (90001, 4, 'backup');
"""


def reset():
    for db in (REF_DB, RX_DB):
        mariadb("mysql", f"DROP DATABASE IF EXISTS {db}; CREATE DATABASE {db} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;")
    subprocess.run(["docker", "exec", "ptero-db", "sh", "-c", f"mariadb-dump -uroot -proot {SRC_DB} | mariadb -uroot -proot {REF_DB}"], check=True)
    mariadb(REF_DB, fixtures_sql())
    subprocess.run(["docker", "exec", "ptero-db", "sh", "-c", f"mariadb-dump -uroot -proot {REF_DB} | mariadb -uroot -proot {RX_DB}"], check=True)


def node_tokens():
    rows = query(REF_DB, "SELECT id, daemon_token_id, daemon_token FROM nodes ORDER BY id")
    return {int(r["id"]): f"{r['daemon_token_id']}.{decrypt(r['daemon_token'])}" for r in rows}


# ---------------------------------------------------------------- http

def call(base, method, path, token=None, body=None, raw_auth=None):
    data = None
    headers = {"Accept": "application/json"}
    if body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    if raw_auth is not None:
        headers["Authorization"] = raw_auth
    elif token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(base + "/api/remote" + path, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            status, text = r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        status, text = e.code, e.read().decode()
    try:
        js = json.loads(text) if text else None
    except ValueError:
        js = {"_raw": text[:300]}
    return status, normalize(js, base)


def normalize(v, base):
    if isinstance(v, str):
        # The throttle's "try again in N seconds" can differ by a second.
        return re.sub(r"in \d+ seconds", "in N seconds", v.replace(base, "{URL}"))
    if isinstance(v, list):
        return [normalize(x, base) for x in v]
    if isinstance(v, dict):
        out = {}
        for k, x in v.items():
            if k == "request_id":
                x = "*"
            out[k] = normalize(x, base)
        return out
    return v


def diff(a, b, path=""):
    if type(a) is not type(b):
        return [f"{path}: {json.dumps(a)[:200]} != {json.dumps(b)[:200]}"]
    if isinstance(a, dict):
        out = []
        if list(a.keys()) != list(b.keys()) and set(a.keys()) == set(b.keys()):
            out.append(f"{path}: key order {list(a.keys())} != {list(b.keys())}")
        for k in sorted(set(a) | set(b)):
            if k not in a or k not in b:
                out.append(f"{path}.{k}: missing on {'ref' if k not in a else 'rx'}")
            else:
                out += diff(a[k], b[k], f"{path}.{k}")
        return out
    if isinstance(a, list):
        if len(a) != len(b):
            return [f"{path}: len {len(a)} != {len(b)}: {json.dumps(a)[:300]} vs {json.dumps(b)[:300]}"]
        out = []
        for i, (x, y) in enumerate(zip(a, b)):
            out += diff(x, y, f"{path}[{i}]")
        return out
    return [] if a == b else [f"{path}: {json.dumps(a)[:200]} != {json.dumps(b)[:200]}"]


RESULTS = []


# Deliberate differences. Pterodactyl's `GET /servers` eager-loads egg
# variables without the per-server join, so the list always sends egg
# defaults instead of the server's own values (the single-server endpoint
# gets them right). Ribbon sends the server's values in both.
LIST_KNOWN = [r"\.settings\.environment\.(BUILD_NUMBER|SERVER_JARFILE|MY_VAR):", r"\.process_configuration\.configs\[0\]\.replace\[4\]\.replace_with: \"default-my-default-my\""]


def check(name, method, path, token=None, body=None, raw_auth=None, db_checks=(), known=()):
    if ONLY and ONLY not in name:
        return None
    rs, rj = call(REF, method, path, token, body, raw_auth)
    xs, xj = call(RX, method, path, token, body, raw_auth)
    problems = []
    if rs != xs:
        problems.append(f"status {rs} != {xs}")
    problems += diff(rj, xj)
    for sql in db_checks:
        a, b = query(REF_DB, sql), query(RX_DB, sql)
        if a != b:
            problems.append(f"db {sql[:80]}: {a} != {b}")
    known_hits = [p for p in problems if any(re.search(k, p) for k in known)]
    problems = [p for p in problems if p not in known_hits]
    RESULTS.append((name, rs, xs, problems, known_hits))
    if VERBOSE:
        print(name, rs, json.dumps(rj)[:2000])
    return rj


# ---------------------------------------------------------------- tests

def run():
    tok = node_tokens()
    n1, n2 = tok[1], tok[2]
    tid1 = n1.split(".")[0]

    # Authentication
    check("auth: no header", "GET", "/servers")
    check("auth: not bearer", "GET", "/servers", raw_auth="Basic abc")
    check("auth: one part", "GET", "/servers", raw_auth="Bearer abc")
    check("auth: empty part", "GET", "/servers", raw_auth=f"Bearer {tid1}.")
    check("auth: wrong token", "GET", "/servers", raw_auth=f"Bearer {tid1}.nope")
    check("auth: unknown id", "GET", "/servers", raw_auth="Bearer nosuchid.nope")
    check("auth: three parts", "GET", "/servers", raw_auth=f"Bearer {n1}.x")

    # Server configurations
    check("servers: list node1", "GET", "/servers", n1, known=LIST_KNOWN)
    check("servers: list node2", "GET", "/servers", n2)
    check("servers: list per_page=2 page=2", "GET", "/servers?per_page=2&page=2", n1, known=LIST_KNOWN)
    check("servers: list per_page=3 page=0", "GET", "/servers?page=0&per_page=3", n1, known=LIST_KNOWN)
    check("servers: list per_page=abc", "GET", "/servers?per_page=abc", n1, known=LIST_KNOWN)
    check("servers: list page beyond", "GET", "/servers?page=9&per_page=4", n1)
    check("servers: list per_page=1 page=5", "GET", "/servers?per_page=1&page=5", n1, known=LIST_KNOWN)
    for s in ("s1", "s2", "s4", "s5", "s6", "s9"):
        check(f"server: details {s}", "GET", f"/servers/{U[s]}", n1)
    check("server: details by short id", "GET", "/servers/11111111", n1)
    check("server: details bungee node2", "GET", f"/servers/{U['s3']}", n2)
    check("server: details wrong node", "GET", f"/servers/{U['s3']}", n1)
    check("server: details unknown", "GET", "/servers/00000000-0000-4000-8000-000000000000", n1)
    check("server: details transfer old node", "GET", f"/servers/{U['s7']}", n1)
    check("server: details transfer new node", "GET", f"/servers/{U['s7']}", n2)

    # Install script
    for s in ("s1", "s2", "s4", "s5"):
        check(f"install: script {s}", "GET", f"/servers/{U[s]}/install", n1)
    check("install: script wrong node", "GET", f"/servers/{U['s1']}/install", n2)
    check("install: script unknown", "GET", "/servers/nope/install", n1)

    srv_cols = "SELECT id, status, installed_at IS NOT NULL AS installed, node_id, allocation_id FROM servers WHERE id = {}"
    check("install: missing successful", "POST", f"/servers/{U['s2']}/install", n1, {})
    check("install: bad boolean", "POST", f"/servers/{U['s2']}/install", n1, {"successful": "maybe"})
    check("install: wrong node", "POST", f"/servers/{U['s2']}/install", n2, {"successful": True})
    check("install: failed reinstall", "POST", f"/servers/{U['s2']}/install", n1, {"successful": False, "reinstall": True}, db_checks=[srv_cols.format(12)])
    check("install: failed", "POST", f"/servers/{U['s2']}/install", n1, {"successful": "0"}, db_checks=[srv_cols.format(12)])
    check("install: success", "POST", f"/servers/{U['s2']}/install", n1, {"successful": True, "reinstall": False}, db_checks=[srv_cols.format(12)])
    check("install: suspended stays", "POST", f"/servers/{U['s9']}/install", n1, {"successful": True, "reinstall": True}, db_checks=[srv_cols.format(19)])

    # SFTP auth
    check("sftp: missing fields", "POST", "/sftp/auth", n1, {})
    check("sftp: bad type", "POST", "/sftp/auth", n1, {"type": "x", "username": "a.b", "password": "c"})
    check("sftp: no server part", "POST", "/sftp/auth", n1, {"username": "owner1", "password": "Password123"})
    check("sftp: owner password", "POST", "/sftp/auth", n1, {"type": "password", "username": "owner1.11111111", "password": "Password123"})
    check("sftp: owner full uuid", "POST", "/sftp/auth", n1, {"username": f"owner1.{U['s1']}", "password": "Password123"})
    check("sftp: admin on others", "POST", "/sftp/auth", n1, {"username": "admin.11111111", "password": "Password123"})
    check("sftp: uppercase short", "POST", "/sftp/auth", n1, {"username": "owner1.1111111A", "password": "Password123"})
    check("sftp: wrong password", "POST", "/sftp/auth", n1, {"username": "owner1.11111114", "password": "nope"},
          db_checks=["SELECT event, actor_id, properties FROM activity_logs WHERE event LIKE 'auth:sftp%' ORDER BY id"])
    check("sftp: unknown user", "POST", "/sftp/auth", n1, {"username": "ghost.11111111", "password": "Password123"})
    check("sftp: server on other node", "POST", "/sftp/auth", n1, {"username": "owner1.11111113", "password": "Password123"})
    check("sftp: dotted username", "POST", "/sftp/auth", n1, {"username": "dotted.user.11111111", "password": "Password123"})
    check("sftp: public key", "POST", "/sftp/auth", n1, {"type": "public_key", "username": "owner1.11111115", "password": KEY_OWNER})
    check("sftp: unknown public key", "POST", "/sftp/auth", n1, {"type": "public_key", "username": "owner1.11111115", "password": KEY_OTHER})
    check("sftp: garbage public key", "POST", "/sftp/auth", n1, {"type": "public_key", "username": "owner1.11111115", "password": "ssh-rsa notbase64"})
    check("sftp: subuser with sftp", "POST", "/sftp/auth", n1, {"username": "sub1.11111114", "password": "Password123"})
    check("sftp: subuser without sftp", "POST", "/sftp/auth", n1, {"username": "nosftp.11111114", "password": "Password123"},
          db_checks=["SELECT event, actor_id FROM activity_logs WHERE event = 'server:sftp.denied' ORDER BY id"])
    check("sftp: no access at all", "POST", "/sftp/auth", n1, {"username": "nosftp.11111111", "password": "Password123"})
    check("sftp: suspended", "POST", "/sftp/auth", n2, {"username": "owner1.11111113", "password": "Password123"})
    check("sftp: subuser suspended", "POST", "/sftp/auth", n2, {"username": "sub1.11111113", "password": "Password123"})
    check("sftp: restoring", "POST", "/sftp/auth", n1, {"username": "owner1.11111116", "password": "Password123"})
    check("sftp: transferring", "POST", "/sftp/auth", n1, {"username": "owner1.11111117", "password": "Password123"})
    for i in range(6):
        check(f"sftp: throttle {i}", "POST", "/sftp/auth", n1, {"username": "thrott.11111119", "password": "bad"})

    # Activity
    act_sql = "SELECT l.event, l.ip, l.actor_type, l.actor_id, l.properties, l.timestamp, s.subject_type, s.subject_id FROM activity_logs l JOIN activity_log_subjects s ON s.activity_log_id = l.id WHERE l.id > 90001 AND l.event LIKE 'server:%' AND l.event IN ('server:console.command','server:file.read','server:sftp.write','server:power.start') ORDER BY l.id"
    check("activity: invalid", "POST", "/activity", n1, {"data": [{"event": "x"}]})
    check("activity: bad uuid and ip", "POST", "/activity", n1, {"data": [{"user": "nope", "server": "nope", "event": 5, "metadata": "x", "ip": "999.1.1.1", "timestamp": 7}]})
    check("activity: missing data", "POST", "/activity", n1, {})
    check("activity: not array", "POST", "/activity", n1, {"data": "x"})
    check("activity: batch", "POST", "/activity", n1, {"data": [
        {"user": "22222222-0000-4000-8000-000000000002", "server": U["s1"], "event": "server:console.command", "metadata": {"command": "say hi"}, "ip": "10.1.2.3", "timestamp": "2026-12-20T10:00:00.123456Z"},
        {"user": "", "server": U["s1"], "event": "server:file.read", "metadata": None, "timestamp": "2026-12-20T10:00:01Z"},
        {"user": "22222222-0000-4000-8000-000000000099", "server": U["s5"], "event": "server:sftp.write", "metadata": {"files": ["/a"]}, "ip": "", "timestamp": "2026-12-20T12:00:01+02:00"},
        {"user": None, "server": U["s3"], "event": "server:power.start", "metadata": {}, "timestamp": "2026-12-20T10:00:02Z"},
        {"user": None, "server": U["s1"], "event": "auth:ignored", "metadata": {}, "timestamp": "2026-12-20T10:00:03Z"},
    ]}, db_checks=[act_sql])

    # Backups
    bk = "SELECT id, is_successful, is_locked, checksum, bytes, completed_at IS NOT NULL AS done, upload_id FROM backups WHERE id = {}"
    check("backup: upload urls no size", "GET", f"/backups/{U['b1']}", n1)
    check("backup: upload urls not s3", "GET", f"/backups/{U['b1']}?size=1000", n1)
    check("backup: upload urls wrong node", "GET", f"/backups/{U['b3']}?size=1000", n1)
    check("backup: upload urls completed", "GET", f"/backups/{U['b2']}?size=1000", n1)
    check("backup: upload urls unknown", "GET", "/backups/nope?size=1000", n1)
    check("backup: status invalid", "POST", f"/backups/{U['b1']}", n1, {"successful": True})
    check("backup: status wrong node", "POST", f"/backups/{U['b3']}", n1, {"successful": True, "checksum": "a", "checksum_type": "sha1", "size": 5})
    check("backup: status already done", "POST", f"/backups/{U['b2']}", n1, {"successful": True, "checksum": "a", "checksum_type": "sha1", "size": 5})
    act_bk = "SELECT l.event, l.properties, GROUP_CONCAT(CONCAT(s.subject_type, ':', s.subject_id) ORDER BY s.subject_type) subj FROM activity_logs l JOIN activity_log_subjects s ON s.activity_log_id = l.id WHERE l.event LIKE 'server:backup%' AND l.id > 90001 GROUP BY l.id ORDER BY l.id"
    check("backup: status success", "POST", f"/backups/{U['b1']}", n1, {"successful": True, "checksum": "deadbeef", "checksum_type": "sha1", "size": 12345, "parts": None}, db_checks=[bk.format(1), act_bk])
    check("backup: status failed", "POST", f"/backups/{U['b5']}", n1, {"successful": False}, db_checks=[bk.format(5), act_bk])
    check("backup: restore wrong node", "POST", f"/backups/{U['b4']}/restore", n2, {"successful": True})
    check("backup: restore failed", "POST", f"/backups/{U['b4']}/restore", n1, {"successful": False}, db_checks=[srv_cols.format(16), act_bk])
    check("backup: restore ok", "POST", f"/backups/{U['b2']}/restore", n1, {"successful": True}, db_checks=[srv_cols.format(11), act_bk])

    # Transfers
    tr = "SELECT id, server_id, successful FROM server_transfers ORDER BY id"
    al = "SELECT id, server_id FROM allocations WHERE id BETWEEN 100 AND 114 ORDER BY id"
    check("transfer: success not transferring", "POST", f"/servers/{U['s1']}/transfer/success", n1)
    check("transfer: failure not transferring", "POST", f"/servers/{U['s1']}/transfer/failure", n1)
    check("transfer: success from old node", "POST", f"/servers/{U['s7']}/transfer/success", n1)
    check("transfer: failure unknown server", "POST", "/servers/nope/transfer/failure", n1)
    check("transfer: success", "POST", f"/servers/{U['s7']}/transfer/success", n2, db_checks=[tr, al, srv_cols.format(17)])
    check("transfer: failure from old node", "POST", f"/servers/{U['s8']}/transfer/failure", n1, db_checks=[tr, al, srv_cols.format(18)])
    check("server: details after transfer", "GET", f"/servers/{U['s7']}", n2)
    check("server: details after transfer old", "GET", f"/servers/{U['s7']}", n1)

    # Reset
    act_reset = "SELECT l.event, l.properties, GROUP_CONCAT(CONCAT(s.subject_type, ':', s.subject_id) ORDER BY s.subject_type) subj FROM activity_logs l JOIN activity_log_subjects s ON s.activity_log_id = l.id WHERE l.event = 'server:backup.restore-failed' GROUP BY l.id ORDER BY l.id"
    mariadb(REF_DB, "UPDATE servers SET status='restoring_backup' WHERE id=16; UPDATE servers SET status='installing' WHERE id=14;")
    mariadb(RX_DB, "UPDATE servers SET status='restoring_backup' WHERE id=16; UPDATE servers SET status='installing' WHERE id=14;")
    check("reset: node1", "POST", "/servers/reset", n1, db_checks=["SELECT id, status FROM servers ORDER BY id", act_reset])
    check("servers: list node1 after", "GET", "/servers", n1, known=LIST_KNOWN)


def main():
    if not os.environ.get("NO_RESET"):
        reset()
    run()
    ok = sum(1 for r in RESULTS if not r[3])
    width = max(len(r[0]) for r in RESULTS)
    for name, rs, xs, problems, known_hits in RESULTS:
        mark = "FAIL" if problems else ("PASS*" if known_hits else "PASS")
        print(f"{mark.ljust(5)}  {name.ljust(width)}  ref={rs} rx={xs}")
        for p in problems[:8]:
            print(f"        {p}")
        if VERBOSE:
            for p in known_hits:
                print(f"        known: {p}")
    print(f"\n{ok}/{len(RESULTS)} passed (PASS* = only known, deliberate differences; VERBOSE=1 shows them)")
    sys.exit(0 if ok == len(RESULTS) else 1)


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--reset":
        reset()
    else:
        main()
