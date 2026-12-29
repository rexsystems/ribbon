#!/usr/bin/env python3
"""Application API compatibility check: Pterodactyl (reference) vs Ribbon.

Both panels must run on databases cloned from the same snapshot with the same
APP_KEY. By default this script re-clones the source database into REF_DB and
RX_DB (and adds fixtures) before running, so it is repeatable:

    REF=http://127.0.0.1:8092 RX=http://127.0.0.1:8101 python3 tests/compat/application_compat.py

A private reference copy can be started with:
    cd /home/user/ref/ptero-live && DB_DATABASE=rx_ref DB_USERNAME=root DB_PASSWORD=root \
        APP_URL=http://127.0.0.1:8092 php artisan serve --host=127.0.0.1 --port=8092

Every request goes to both panels in the same order; responses are compared
(status + JSON) after replacing the panel URLs and, for rows created during
the run, masking volatile values (uuids, tokens, timestamps).
"""
import json
import os
import subprocess
import sys
import urllib.error
import urllib.request

REF = os.environ.get("REF", "http://127.0.0.1:8092")
RX = os.environ.get("RX", "http://127.0.0.1:8101")
SRC_DB = os.environ.get("SRC_DB", "panel")
REF_DB = os.environ.get("REF_DB", "rx_ref")
RX_DB = os.environ.get("RX_DB", "rx_app")
ENV_FILE = os.environ.get("REF_ENV", "/home/user/ref/ptero-live/.env")
KEYS = dict(l.strip().split("=", 1) for l in open(os.environ.get("KEYS", "/home/user/ref/keys.txt")) if "=" in l)
APP = KEYS["APP"]
ONLY = os.environ.get("ONLY")  # substring filter on test names

BOB_KEY = "ptlc_bobfixture1" + "bobtokenbobtokenbobtokenbobtoken"
LIMITED_KEY = "ptla_limitedkey1" + "limtokenlimtokenlimtokenlimtoken"
READONLY_KEY = "ptla_readonlyke1" + "rotokenrotokenrotokenrotokenroto"

VOLATILE = {"uuid", "identifier", "created_at", "updated_at", "token", "token_id", "daemon_token_id", "secret_token", "username", "password", "P_SERVER_UUID", "exported_at"}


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
    out = subprocess.run(["php", "-r", php, ENV_FILE, *values], capture_output=True, check=True).stdout.decode().split()
    return out


def fixtures_sql():
    bob_tok, lim_tok, ro_tok, root_pw, db_pw = encrypt(BOB_KEY[16:], LIMITED_KEY[16:], READONLY_KEY[16:], "root", "fixturepw")
    T = "'2026-12-01 10:00:00'"
    return f"""
SET FOREIGN_KEY_CHECKS=1;
INSERT INTO users (id, external_id, uuid, username, email, name_first, name_last, password, language, root_admin, use_totp, gravatar, created_at, updated_at)
  VALUES (50, 'bob-ext', '0b0b0b0b-0000-4000-8000-000000000050', 'bob', 'bob@example.com', 'Bob', 'Builder', '$2y$10$abcdefghijklmnopqrstuuJ7aW8m2Yf1Gq9b3QvZx5mM0q6Yz1Q2a', 'en', 0, 0, 1, {T}, {T}),
         (52, NULL, '0b0b0b0b-0000-4000-8000-000000000052', 'carol', 'carol@example.com', 'Carol', 'C', '$2y$10$abcdefghijklmnopqrstuuJ7aW8m2Yf1Gq9b3QvZx5mM0q6Yz1Q2a', 'en', 0, 1, 1, {T}, {T});
INSERT INTO api_keys (user_id, key_type, identifier, token, allowed_ips, memo, created_at, updated_at, r_servers, r_nodes, r_allocations, r_users, r_locations, r_nests, r_eggs, r_database_hosts, r_server_databases)
  VALUES (50, 1, 'ptlc_bobfixture1', '{bob_tok}', '[]', 'bob', {T}, {T}, 0,0,0,0,0,0,0,0,0),
         (1, 2, 'ptla_limitedkey1', '{lim_tok}', '[]', 'limited', {T}, {T}, 0,0,0,1,0,0,0,0,0),
         (1, 2, 'ptla_readonlyke1', '{ro_tok}', '[]', 'readonly', {T}, {T}, 1,1,1,1,1,1,1,1,1);
INSERT INTO locations (id, short, `long`, created_at, updated_at) VALUES (50, 'fx', 'Fixture land', {T}, {T});
INSERT INTO nodes (id, uuid, public, name, description, location_id, fqdn, scheme, behind_proxy, maintenance_mode, memory, memory_overallocate, disk, disk_overallocate, upload_size, daemon_token_id, daemon_token, daemonListen, daemonSFTP, daemonBase, created_at, updated_at)
  VALUES (50, '0e0e0e0e-0000-4000-8000-000000000050', 1, 'fixture-node', 'Offline fixture node', 50, 'Fixture.Example.com', 'https', 0, 0, 2048, 10, 10000, -1, 50, 'fxtokenid0000050', '{root_pw}', 8099, 2099, '/srv/daemon', {T}, {T});
INSERT INTO allocations (id, node_id, ip, ip_alias, port, server_id, notes, created_at, updated_at) VALUES
  (500, 1, '127.0.0.1', NULL, 30000, NULL, 'primary', {T}, {T}),
  (501, 1, '127.0.0.1', 'alias.local', 30001, NULL, NULL, {T}, {T}),
  (502, 1, '127.0.0.1', NULL, 30002, NULL, NULL, {T}, {T}),
  (510, 50, '10.0.0.5', NULL, 31000, NULL, NULL, {T}, {T}),
  (511, 50, '10.0.0.5', NULL, 31001, NULL, NULL, {T}, {T});
INSERT INTO servers (id, external_id, uuid, uuidShort, node_id, name, description, status, skip_scripts, owner_id, memory, swap, disk, io, cpu, threads, oom_disabled, allocation_id, nest_id, egg_id, startup, image, allocation_limit, database_limit, backup_limit, created_at, updated_at, installed_at)
  VALUES (50, 'ext-50', '5e5e5e5e-0000-4000-8000-000000000050', '5e5e5e5e', 1, 'Fixture One', 'first', NULL, 0, 50, 512, 0, 1024, 500, 100, NULL, 1, 500, 1, 15, 'ash /home/container/server.sh {{{{SERVER_PORT}}}} {{{{GREETING}}}}', '~ribbon-wings/yolk:test', 2, 3, 1, {T}, {T}, {T}),
         (51, NULL, '5e5e5e5e-0000-4000-8000-000000000051', '5e5e5e51', 50, 'Fixture Two', '', 'suspended', 1, 50, 1024, -1, 2048, 500, 0, '0-1', 0, 510, 1, 5, 'java -jar {{{{SERVER_JARFILE}}}}', 'ghcr.io/pterodactyl/yolks:java_17', NULL, NULL, 0, {T}, {T}, NULL);
UPDATE allocations SET server_id = 50 WHERE id IN (500, 501);
UPDATE allocations SET server_id = 51 WHERE id = 510;
INSERT INTO server_variables (server_id, variable_id, variable_value, created_at, updated_at) SELECT 50, id, 'hi there', {T}, {T} FROM egg_variables WHERE egg_id = 15 AND env_variable = 'GREETING';
INSERT INTO server_variables (server_id, variable_id, variable_value, created_at, updated_at) SELECT 51, id, 'paper.jar', {T}, {T} FROM egg_variables WHERE egg_id = 5 AND env_variable = 'SERVER_JARFILE';
INSERT INTO subusers (id, user_id, server_id, permissions, created_at, updated_at) VALUES (50, 1, 50, '["control.console","file.read"]', {T}, {T});
INSERT INTO database_hosts (id, name, host, port, username, password, max_databases, node_id, created_at, updated_at) VALUES (50, 'local-maria', '127.0.0.1', 3306, 'root', '{root_pw}', NULL, 1, {T}, {T});
INSERT INTO `databases` (id, server_id, database_host_id, `database`, username, remote, password, max_connections, created_at, updated_at) VALUES (50, 50, 50, 's50_fixture', 'u50_fixture', '%', '{db_pw}', 0, {T}, {T});
INSERT INTO mounts (id, uuid, name, description, source, target, read_only, user_mountable) VALUES (50, '3e3e3e3e-0000-4000-8000-000000000050', 'shared', 'Shared files', '/srv/shared', '/mnt/shared', 1, 0);
INSERT INTO egg_mount (egg_id, mount_id) VALUES (15, 50);
INSERT INTO mount_node (node_id, mount_id) VALUES (1, 50);
INSERT INTO mount_server (server_id, mount_id) VALUES (50, 50);
INSERT INTO eggs (id, uuid, nest_id, author, name, description, features, docker_images, file_denylist, update_url, config_files, config_startup, config_logs, config_stop, config_from, startup, script_container, copy_script_from, script_entry, script_is_privileged, script_install, created_at, updated_at, force_outgoing_ip)
  SELECT 50, 'eeeeeeee-0000-4000-8000-000000000050', 1, 'child@example.com', 'Child Egg', NULL, NULL, '{{"Java 17":"ghcr.io/pterodactyl/yolks:java_17"}}', '[]', NULL, '{{}}', NULL, NULL, NULL, 5, 'java -jar child.jar', 'alpine:3.4', 5, 'ash', 1, NULL, {T}, {T}, 0;
"""


def clone():
    sql = fixtures_sql()
    for db in (REF_DB, RX_DB):
        # Re-import table by table (the dump drops and recreates each table), so
        # running panels keep their connections to the database.
        subprocess.run(["docker", "exec", "ptero-db", "sh", "-c", f"mariadb -uroot -proot -e 'CREATE DATABASE IF NOT EXISTS {db}' && mariadb-dump -uroot -proot {SRC_DB} | mariadb -uroot -proot {db}"], check=True)
        mariadb(db, sql)


def call(base, method, path, body=None, key=APP, raw=None):
    url = base + "/api/application" + path
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Authorization", f"Bearer {key}")
    req.add_header("Accept", "application/json")
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=90) as r:
            status, b = r.status, r.read()
    except urllib.error.HTTPError as e:
        status, b = e.code, e.read()
    try:
        parsed = json.loads(b) if b.strip() else None
    except Exception:
        parsed = b.decode(errors="replace")[:300]
    return status, parsed


def normalize(v, volatile, path=""):
    if isinstance(v, dict):
        out = {}
        for k, x in v.items():
            if volatile and k in VOLATILE and x is not None:
                out[k] = "<volatile>"
            else:
                out[k] = normalize(x, volatile, f"{path}.{k}")
        return out
    if isinstance(v, list):
        return [normalize(x, volatile, path) for x in v]
    if isinstance(v, str):
        return v.replace(REF, "{URL}").replace(RX, "{URL}")
    return v


def diff(a, b, path="", out=None):
    out = [] if out is None else out
    if len(out) > 6:
        return out
    if type(a) is not type(b) and not (isinstance(a, (int, float)) and isinstance(b, (int, float)) and not isinstance(a, bool) and not isinstance(b, bool)):
        out.append(f"{path or '/'}: ref={json.dumps(a)[:160]} rx={json.dumps(b)[:160]}")
    elif isinstance(a, dict):
        for k in sorted(set(a) | set(b)):
            if k not in a:
                out.append(f"{path}.{k}: only in rx")
            elif k not in b:
                out.append(f"{path}.{k}: only in ref")
            else:
                diff(a[k], b[k], f"{path}.{k}", out)
    elif isinstance(a, list):
        if len(a) != len(b):
            out.append(f"{path}: len ref={len(a)} rx={len(b)}")
        for i, (x, y) in enumerate(zip(a, b)):
            diff(x, y, f"{path}[{i}]", out)
    elif a != b:
        out.append(f"{path or '/'}: ref={json.dumps(a)[:160]} rx={json.dumps(b)[:160]}")
    return out


results = []


def check(name, method, path, body=None, key=APP, volatile=False, raw=None, ignore=()):
    if ONLY and ONLY not in name:
        return None, None
    s1, j1 = call(REF, method, path, body, key, raw)
    s2, j2 = call(RX, method, path, body, key, raw)
    n1, n2 = normalize(j1, volatile), normalize(j2, volatile)
    for p in ignore:
        for n in (n1, n2):
            drop(n, p)
    problems = []
    if s1 != s2:
        problems.append(f"status ref={s1} rx={s2}")
    problems += diff(n1, n2)
    ok = not problems
    results.append((name, ok, problems))
    print(("PASS " if ok else "FAIL ") + f"{name}  [{method} {path}] -> {s1}" + ("" if ok else "\n      " + "\n      ".join(problems)), flush=True)
    return j1, j2


def drop(obj, dotted):
    parts = dotted.split(".")
    cur = obj
    for p in parts[:-1]:
        if isinstance(cur, dict):
            cur = cur.get(p)
        elif isinstance(cur, list) and p == "*":
            for x in cur:
                drop(x, ".".join(parts[parts.index(p) + 1:]))
            return
        else:
            return
    if isinstance(cur, dict):
        cur.pop(parts[-1], None)


def smoke(name, method, path, body=None, expect=200, key=APP, check_fn=None, raw=None):
    if ONLY and ONLY not in name:
        return None
    st, j = call(RX, method, path, body, key, raw)
    problems = []
    if st != expect:
        problems.append(f"status {st} != {expect}: {json.dumps(j)[:300]}")
    elif check_fn:
        try:
            msg = check_fn(j)
            if msg:
                problems.append(msg)
        except Exception as e:  # noqa: BLE001
            problems.append(f"check failed: {e!r} on {json.dumps(j)[:300]}")
    results.append(("rx-only " + name, not problems, problems))
    print(("PASS " if not problems else "FAIL ") + f"rx-only {name}  [{method} {path}] -> {st}" + ("" if not problems else "\n      " + "\n      ".join(problems)), flush=True)
    return j


def ribbon_additions():
    smoke("overview", "GET", "/overview", check_fn=lambda j: None if j["counts"]["servers"] >= 1 else "bad counts")
    smoke("overview non-admin", "GET", "/overview", key=BOB_KEY, expect=403)
    smoke("settings get", "GET", "/settings", check_fn=lambda j: None if j["attributes"]["app_name"] else "no app_name")
    smoke("settings invalid", "PATCH", "/settings", {"require_2fa": 5, "allocation_auto_start": 1, "mail_from_address": "bad"}, expect=422)
    smoke("settings update", "PATCH", "/settings", {"app_name": "Ribbon Test", "require_2fa": 1, "recaptcha_enabled": False, "allocation_auto_enabled": True, "allocation_auto_start": 30000, "allocation_auto_end": 30100},
          check_fn=lambda j: None if (j["attributes"]["app_name"], j["attributes"]["require_2fa"], j["attributes"]["allocation_auto_enabled"], j["attributes"]["allocation_auto_end"]) == ("Ribbon Test", 1, True, 30100) else f"not saved: {j}")
    stored = subprocess.run(["docker", "exec", "ptero-db", "mariadb", "-uroot", "-proot", RX_DB, "-N", "-e", "SELECT `key`, value FROM settings ORDER BY `key`"], capture_output=True).stdout.decode()
    ok = "settings::app:name\tRibbon Test" in stored and "settings::pterodactyl:client_features:allocations:enabled\ttrue" in stored and "settings::pterodactyl:auth:2fa_required\t1" in stored
    results.append(("rx-only settings stored with Pterodactyl keys", ok, [] if ok else [stored]))
    print(("PASS " if ok else "FAIL ") + "rx-only settings stored with Pterodactyl keys")
    admin_account = KEYS["CLIENT"]  # root admin account key: keys can't be managed with application keys
    smoke("api-keys app key refused", "GET", "/api-keys", expect=403)
    smoke("api-keys list", "GET", "/api-keys", key=admin_account, check_fn=lambda j: None if any(k["attributes"]["identifier"] == "ptla_limitedkey1" for k in j["data"]) else "fixture key missing")
    created = smoke("api-keys create", "POST", "/api-keys", {"memo": "compat", "allowed_ips": [], "r_users": 3, "r_servers": 1}, key=admin_account, expect=201,
                    check_fn=lambda j: None if j["meta"]["secret_token"].startswith("ptla_") and len(j["meta"]["secret_token"]) == 48 else "bad secret")
    smoke("api-keys create invalid", "POST", "/api-keys", {"memo": None, "r_users": 9}, key=admin_account, expect=422)
    if created and "meta" in created:
        secret = created["meta"]["secret_token"]
        smoke("api-keys new key works", "GET", "/users", key=secret)
        smoke("api-keys new key acl", "GET", "/nodes", key=secret, expect=403)
        smoke("api-keys app key can't mint keys", "POST", "/api-keys", {"memo": "x"}, key=secret, expect=403)
        smoke("api-keys delete", "DELETE", "/api-keys/" + created["attributes"]["identifier"], key=admin_account, expect=204)
        smoke("api-keys deleted key refused", "GET", "/users", key=secret, expect=401)
    smoke("database-hosts list", "GET", "/database-hosts?include=databases", check_fn=lambda j: None if j["data"][0]["attributes"]["relationships"]["databases"]["data"] else "no databases include")
    smoke("database-hosts create unreachable", "POST", "/database-hosts", {"name": "bad", "host": "127.0.0.1", "port": 1, "username": "root", "password": "x"}, expect=400)
    host = smoke("database-hosts create", "POST", "/database-hosts", {"name": "maria2", "host": "127.0.0.1", "port": 3306, "username": "root", "password": "root", "node_id": 1}, expect=201)
    if host:
        hid = host["attributes"]["id"]
        smoke("database-hosts update", "PATCH", f"/database-hosts/{hid}", {"name": "maria3"}, check_fn=lambda j: None if j["attributes"]["name"] == "maria3" else "not renamed")
        smoke("database-hosts delete", "DELETE", f"/database-hosts/{hid}", expect=204)
    smoke("database-hosts delete in use", "DELETE", "/database-hosts/50", expect=400)
    smoke("mounts list", "GET", "/mounts?include=eggs,nodes,servers", check_fn=lambda j: None if j["data"][0]["attributes"]["relationships"]["servers"]["data"][0]["attributes"]["id"] == 50 else "bad include")
    smoke("mounts create invalid", "POST", "/mounts", {"name": "x", "source": "/etc/pterodactyl", "target": "/home/container"}, expect=422)
    m = smoke("mounts create", "POST", "/mounts", {"name": "media", "description": "d", "source": "/srv/media", "target": "/mnt/media", "read_only": True}, expect=201)
    if m:
        mid = m["attributes"]["id"]
        smoke("mounts update", "PATCH", f"/mounts/{mid}", {"user_mountable": True}, check_fn=lambda j: None if j["attributes"]["user_mountable"] else "not updated")
        smoke("mounts attach eggs", "POST", f"/mounts/{mid}/eggs", {"eggs": [15, 5]}, expect=204)
        smoke("mounts attach nodes", "POST", f"/mounts/{mid}/nodes", {"nodes": [1]}, expect=204)
        smoke("mounts attach bad egg", "POST", f"/mounts/{mid}/eggs", {"eggs": [9999]}, expect=422)
        smoke("mounts view", "GET", f"/mounts/{mid}?include=eggs,nodes", check_fn=lambda j: None if len(j["attributes"]["relationships"]["eggs"]["data"]) == 2 else "eggs not attached")
        smoke("mounts detach eggs", "DELETE", f"/mounts/{mid}/eggs", {"eggs": [5]}, expect=204)
        smoke("server mount add", "POST", f"/servers/50/mounts", {"mount_id": mid}, expect=204)
        smoke("server mount remove", "DELETE", f"/servers/50/mounts/{mid}", expect=204)
        smoke("node config lists mounts", "GET", "/nodes/1/configuration", check_fn=lambda j: None if "/srv/media" in j["allowed_mounts"] else "mount missing")
        smoke("mounts delete", "DELETE", f"/mounts/{mid}", expect=204)
    n = smoke("nests create", "POST", "/nests", {"name": "Compat Nest", "description": "x"}, expect=201)
    if n:
        nid = n["attributes"]["id"]
        smoke("nests update", "PATCH", f"/nests/{nid}", {"name": "Compat Nest 2"}, check_fn=lambda j: None if j["attributes"]["name"] == "Compat Nest 2" else "not renamed")
        egg = smoke("eggs create", "POST", f"/nests/{nid}/eggs", {"name": "Compat Egg", "docker_images": {"Alpine": "alpine:3.20"}, "startup": "./run", "config": {"files": {}, "startup": {"done": "ready"}, "logs": {}, "stop": "^C", "file_denylist": ["a.txt"], "extends": None}, "script": {"privileged": True, "install": "#!/bin/ash\necho hi\n", "entry": "ash", "container": "alpine:3.20", "extends": None}}, expect=201,
                    check_fn=lambda j: None if j["attributes"]["config"]["startup"] == {"done": "ready"} and j["attributes"]["docker_image"] == "alpine:3.20" else "bad egg")
        smoke("eggs create invalid", "POST", f"/nests/{nid}/eggs", {"name": "", "docker_images": [], "config": {"extends": 9999}}, expect=422)
        if egg:
            eid = egg["attributes"]["id"]
            smoke("eggs update", "PATCH", f"/nests/{nid}/eggs/{eid}", {"startup": "./run2", "script": {"install": "#!/bin/ash\n"}}, check_fn=lambda j: None if j["attributes"]["startup"] == "./run2" and j["attributes"]["script"]["install"] == "#!/bin/ash" else f"not updated {j['attributes']['script']}")
            smoke("eggs update bad parent", "PATCH", f"/nests/{nid}/eggs/{eid}", {"config": {"extends": 15}}, expect=400)
            v = smoke("variables create", "POST", f"/nests/{nid}/eggs/{eid}/variables", {"name": "Version", "env_variable": "VERSION", "default_value": "1", "user_viewable": True, "user_editable": True, "rules": "required|string|max:20"}, expect=201)
            smoke("variables reserved", "POST", f"/nests/{nid}/eggs/{eid}/variables", {"name": "Port", "env_variable": "SERVER_PORT", "default_value": "1", "rules": "required"}, expect=422)
            smoke("variables reserved lowercase", "POST", f"/nests/{nid}/eggs/{eid}/variables", {"name": "Port", "env_variable": "server_port", "default_value": "1", "rules": "required"}, expect=400)
            smoke("variables bad rule", "POST", f"/nests/{nid}/eggs/{eid}/variables", {"name": "X", "env_variable": "XX", "default_value": "1", "rules": "required|bogus"}, expect=400)
            smoke("variables duplicate", "POST", f"/nests/{nid}/eggs/{eid}/variables", {"name": "Version", "env_variable": "VERSION", "default_value": "1", "rules": "required"}, expect=400)
            if v:
                vid = v["attributes"]["id"]
                smoke("variables update", "PATCH", f"/nests/{nid}/eggs/{eid}/variables/{vid}", {"default_value": "2", "user_editable": False}, check_fn=lambda j: None if j["attributes"]["default_value"] == "2" and not j["attributes"]["user_editable"] else "not updated")
            exp = smoke("eggs export", "GET", f"/nests/{nid}/eggs/{eid}/export", check_fn=lambda j: None if j["meta"]["version"] == "PTDL_v2" and j["variables"][0]["env_variable"] == "VERSION" else "bad export")
            if exp:
                imp = smoke("eggs import", "POST", f"/nests/{nid}/eggs/import", raw=json.dumps(exp).encode(), expect=201, check_fn=lambda j: None if j["attributes"]["name"] == "Compat Egg" else "bad import")
                smoke("eggs import garbage", "POST", f"/nests/{nid}/eggs/import", {"meta": {"version": "nope"}}, expect=400)
                if imp:
                    smoke("eggs delete imported", "DELETE", f"/nests/{nid}/eggs/{imp['attributes']['id']}", expect=204)
            if v:
                smoke("variables delete", "DELETE", f"/nests/{nid}/eggs/{eid}/variables/{v['attributes']['id']}", expect=204)
            smoke("eggs delete", "DELETE", f"/nests/{nid}/eggs/{eid}", expect=204)
        smoke("nests delete", "DELETE", f"/nests/{nid}", expect=204)
    smoke("eggs delete in use", "DELETE", "/nests/1/eggs/15", expect=400)
    smoke("eggs delete parent", "DELETE", "/nests/1/eggs/5", expect=400)
    smoke("nests delete in use", "DELETE", "/nests/1", expect=400)
    smoke("node system offline", "GET", "/nodes/50/system", check_fn=lambda j: None if j.get("online") is False and j.get("reason") and j.get("url", "").startswith("http") else f"expected offline with a reason, got {j}")
    smoke("node reset-token", "POST", "/nodes/50/reset-token", check_fn=lambda j: None if j["token_id"] != "fxtokenid0000050" and len(j["token"]) == 64 else "token not rotated")
    smoke("server transfer invalid", "POST", "/servers/50/transfer", {"node_id": 999, "allocation_id": 500}, expect=422)
    smoke("server transfer (daemon offline)", "POST", "/servers/50/transfer", {"node_id": 50, "allocation_id": 511, "allocation_additional": []}, expect=504)
    smoke("server transfer rolled back", "GET", "/servers/50?include=transfer", check_fn=lambda j: None if j["attributes"]["relationships"]["transfer"]["object"] == "null_resource" else "transfer row left behind")


def main():
    if "--no-clone" not in sys.argv:
        clone()
    # ---------------- users ----------------
    check("users list", "GET", "/users")
    check("users include servers", "GET", "/users?include=servers")
    check("users include unknown", "GET", "/users?include=foo,servers")
    check("users nested include", "GET", "/users?include=servers.allocations,servers.node")
    check("users filter email", "GET", "/users?filter[email]=BOB")
    check("users filter username list", "GET", "/users?filter[username]=adm,bo")
    check("users filter uuid", "GET", "/users?filter[uuid]=0b0b0b0b")
    check("users filter external_id", "GET", "/users?filter[external_id]=bob")
    check("users filter like escape", "GET", "/users?filter[email]=%25")
    check("users filter unknown", "GET", "/users?filter[name]=x")
    check("users sort -id", "GET", "/users?sort=-id")
    check("users sort uuid", "GET", "/users?sort=uuid")
    check("users sort bad", "GET", "/users?sort=email,-name")
    check("users page 2", "GET", "/users?per_page=1&page=2")
    check("users per_page 0", "GET", "/users?per_page=0")
    check("users view", "GET", "/users/50?include=servers")
    check("users view 404", "GET", "/users/9999")
    check("users view non-numeric", "GET", "/users/abc")
    check("users external", "GET", "/users/external/bob-ext")
    check("users external 404", "GET", "/users/external/nope")
    check("users non-admin 403", "GET", "/users", key=BOB_KEY)
    check("users limited key ok", "GET", "/users?include=servers", key=LIMITED_KEY)
    check("users limited key no write", "POST", "/users", {"email": "x@example.com"}, key=LIMITED_KEY)
    check("users limited key nodes 403", "GET", "/nodes", key=LIMITED_KEY)
    check("users create empty", "POST", "/users", {})
    check("users create invalid", "POST", "/users", {"email": "bad", "username": "a b", "first_name": "", "language": "xx", "root_admin": "x", "external_id": 5})
    check("users create duplicate", "POST", "/users", {"email": "bob@example.com", "username": "bob", "first_name": "x", "last_name": "y", "external_id": "bob-ext"})
    check("users create long", "POST", "/users", {"email": "a@b.c", "username": "x" * 200, "first_name": "y" * 192, "last_name": "z"})
    check("users create", "POST", "/users", {"email": "new@example.com", "username": "newbie", "first_name": "New", "last_name": "User"}, volatile=True)
    check("users create with password", "POST", "/users", {"email": "pw@example.com", "username": "pwuser", "first_name": "P", "last_name": "W", "password": "secret123", "root_admin": True, "language": "en", "external_id": "pw-1"}, volatile=True)
    check("users update missing", "PATCH", "/users/50", {"email": "bob2@example.com"})
    check("users update", "PATCH", "/users/50", {"email": "bob2@example.com", "username": "bob", "first_name": "Bobby", "last_name": "B", "external_id": "bob-ext"}, volatile=True)
    check("users update dup email", "PATCH", "/users/52", {"email": "bob2@example.com", "username": "carol", "first_name": "C", "last_name": "C"})
    check("users delete with servers", "DELETE", "/users/50")
    check("users delete", "DELETE", "/users/52")
    check("users delete 404", "DELETE", "/users/52")

    # ---------------- locations ----------------
    check("locations list", "GET", "/locations")
    check("locations include", "GET", "/locations?include=nodes,servers")
    check("locations filter short", "GET", "/locations?filter[short]=F")
    check("locations filter long", "GET", "/locations?filter[long]=roman")
    check("locations sort -id", "GET", "/locations?sort=-id")
    check("locations sort bad", "GET", "/locations?sort=short")
    check("locations view", "GET", "/locations/50?include=nodes")
    check("locations view 404", "GET", "/locations/999")
    check("locations create empty", "POST", "/locations", {})
    check("locations create dup", "POST", "/locations", {"short": "fx", "long": "x"})
    check("locations create too long", "POST", "/locations", {"short": "s" * 61, "long": 5})
    check("locations create", "POST", "/locations", {"short": "new", "long": "New place"}, volatile=True)
    check("locations update only long", "PATCH", "/locations/50", {"long": "Changed"})
    check("locations update", "PATCH", "/locations/50", {"short": "fx", "long": "Changed"}, volatile=True)
    check("locations delete with nodes", "DELETE", "/locations/50")
    check("locations delete", "DELETE", "/locations/51")

    # ---------------- nodes ----------------
    check("nodes list", "GET", "/nodes")
    check("nodes include all", "GET", "/nodes?include=allocations,location,servers")
    check("nodes filter name", "GET", "/nodes?filter[name]=FIXTURE")
    check("nodes filter fqdn", "GET", "/nodes?filter[fqdn]=example")
    check("nodes filter token id", "GET", "/nodes?filter[daemon_token_id]=fxtoken")
    check("nodes sort -memory", "GET", "/nodes?sort=-memory")
    check("nodes sort disk,uuid", "GET", "/nodes?sort=disk,uuid")
    check("nodes view", "GET", "/nodes/50?include=location,servers")
    check("nodes view 404", "GET", "/nodes/999")
    check("nodes configuration", "GET", "/nodes/50/configuration", ignore=("remote",))
    check("nodes configuration node1", "GET", "/nodes/1/configuration", ignore=("remote",))
    check("nodes configuration read-only key", "GET", "/nodes/1/configuration", key=READONLY_KEY)
    check("nodes deployable", "GET", "/nodes/deployable?memory=100&disk=100")
    check("nodes deployable paged", "GET", "/nodes/deployable?memory=100&disk=100&page=1&per_page=1")
    check("nodes deployable location", "GET", "/nodes/deployable?memory=100&disk=100&location_ids[]=50")
    check("nodes deployable none", "GET", "/nodes/deployable?memory=100000000&disk=1")
    check("nodes deployable invalid", "GET", "/nodes/deployable?memory=abc&location_ids[]=x")
    check("nodes deployable missing", "GET", "/nodes/deployable")
    check("nodes create empty", "POST", "/nodes", {})
    check("nodes create invalid", "POST", "/nodes", {"name": "bad name!", "location_id": 999, "fqdn": "x", "scheme": "http", "memory": 0, "memory_overallocate": -2, "disk": "abc", "disk_overallocate": 0, "daemon_listen": 70000, "daemon_sftp": 0, "daemon_base": "relative", "upload_size": 0, "public": "yes"})
    created_node = {"name": "created-node", "location_id": 50, "fqdn": "node.example.com", "scheme": "https", "memory": 1024, "memory_overallocate": 0, "disk": 5000, "disk_overallocate": 0, "daemon_listen": 8098, "daemon_sftp": 2098, "upload_size": 200, "description": "new"}
    check("nodes create", "POST", "/nodes", created_node, volatile=True)
    check("nodes update (daemon offline)", "PATCH", "/nodes/51", dict(created_node, name="renamed-node", daemon_base="/srv/x"), volatile=True)
    check("nodes view after update", "GET", "/nodes/51", volatile=True)
    check("nodes update missing", "PATCH", "/nodes/51", {"name": "only-name"})
    check("nodes delete with servers", "DELETE", "/nodes/1")
    check("nodes delete", "DELETE", "/nodes/51")

    # ---------------- allocations ----------------
    check("allocations list", "GET", "/nodes/1/allocations")
    check("allocations include", "GET", "/nodes/1/allocations?include=node,server")
    check("allocations filter ip", "GET", "/nodes/1/allocations?filter[ip]=127.0.0.1&per_page=3")
    check("allocations filter port", "GET", "/nodes/1/allocations?filter[port]=30001")
    check("allocations filter ports list", "GET", "/nodes/1/allocations?filter[port]=30001,30002")
    check("allocations filter alias", "GET", "/nodes/1/allocations?filter[ip_alias]=ALIAS")
    check("allocations filter server_id", "GET", "/nodes/1/allocations?filter[server_id]=50")
    check("allocations filter unassigned", "GET", "/nodes/1/allocations?filter[server_id]=false")
    check("allocations sort ignored", "GET", "/nodes/1/allocations?sort=-port")
    check("allocations filter bad", "GET", "/nodes/1/allocations?filter[notes]=x")
    check("allocations 404 node", "GET", "/nodes/999/allocations")
    check("allocations create empty", "POST", "/nodes/50/allocations", {})
    check("allocations create int ports", "POST", "/nodes/50/allocations", {"ip": "10.0.0.6", "ports": [25565]})
    check("allocations create bad mapping", "POST", "/nodes/50/allocations", {"ip": "10.0.0.6", "ports": ["abc"]})
    check("allocations create low port", "POST", "/nodes/50/allocations", {"ip": "10.0.0.6", "ports": ["1024"]})
    check("allocations create too many", "POST", "/nodes/50/allocations", {"ip": "10.0.0.6", "ports": ["20000-21500"]})
    check("allocations create bad cidr", "POST", "/nodes/50/allocations", {"ip": "10.0.0.0/24", "ports": ["25565"]})
    check("allocations create bad ip", "POST", "/nodes/50/allocations", {"ip": "999.1.1.1", "ports": ["25565"]})
    check("allocations create", "POST", "/nodes/50/allocations", {"ip": "10.0.0.6", "alias": "six", "ports": ["25565", "25600-25603"]})
    check("allocations create cidr", "POST", "/nodes/50/allocations", {"ip": "10.0.1.0/31", "ports": ["26000"]})
    check("allocations after create", "GET", "/nodes/50/allocations?per_page=100", volatile=True)
    check("allocations delete assigned", "DELETE", "/nodes/1/allocations/500")
    check("allocations delete wrong node", "DELETE", "/nodes/50/allocations/502")
    check("allocations delete", "DELETE", "/nodes/1/allocations/502")

    # ---------------- nests / eggs ----------------
    check("nests list", "GET", "/nests")
    check("nests include", "GET", "/nests?include=eggs,servers")
    check("nests page", "GET", "/nests?per_page=2&page=2")
    check("nests view", "GET", "/nests/1?include=eggs")
    check("nests view 404", "GET", "/nests/99")
    check("eggs list", "GET", "/nests/1/eggs")
    check("eggs list include all", "GET", "/nests/1/eggs?include=nest,servers,config,script,variables")
    check("eggs view", "GET", "/nests/1/eggs/15?include=variables,nest,servers")
    check("eggs view inherited", "GET", "/nests/1/eggs/50?include=config,script", ignore=("attributes.config.files",))
    check("eggs view wrong nest", "GET", "/nests/2/eggs/15")
    check("eggs limited key", "GET", "/nests/1/eggs/15", key=LIMITED_KEY)

    # ---------------- servers ----------------
    check("servers list", "GET", "/servers")
    check("servers include all", "GET", "/servers?include=allocations,user,subusers,nest,egg,variables,location,node,databases", volatile=True)
    check("servers include limited key", "GET", "/servers?include=user,node", key=READONLY_KEY, volatile=True)
    check("servers filter name", "GET", "/servers?filter[name]=two")
    check("servers filter uuidShort", "GET", "/servers?filter[uuidShort]=5e5e5e51")
    check("servers filter image", "GET", "/servers?filter[image]=yolk")
    check("servers filter external", "GET", "/servers?filter[external_id]=ext")
    check("servers sort -id", "GET", "/servers?sort=-id")
    check("servers sort bad", "GET", "/servers?sort=name")
    check("servers search too long", "GET", "/servers?search=" + "x" * 101)
    check("servers view", "GET", "/servers/50?include=allocations,variables,databases,subusers")
    check("servers view 404", "GET", "/servers/999")
    check("servers external", "GET", "/servers/external/ext-50?include=user", volatile=True)
    check("servers external 404", "GET", "/servers/external/none")
    check("servers create empty", "POST", "/servers", {})
    base = {
        "name": "Created", "user": 50, "egg": 15, "docker_image": "~ribbon-wings/yolk:test", "startup": "ash /home/container/server.sh",
        "environment": {"GREETING": "hello"}, "limits": {"memory": 128, "swap": 0, "disk": 512, "io": 500, "cpu": 50},
        "feature_limits": {"databases": 1, "backups": 1}, "allocation": {"default": 502},
    }
    check("servers create invalid", "POST", "/servers", dict(base, user=999, egg="x", docker_image="bad image$", limits={"memory": -1, "io": 5, "threads": "a"}, feature_limits={}, allocation={"default": 500, "additional": ["x"]}))
    check("servers create bad env", "POST", "/servers", dict(base, environment={"GREETING": "x" * 30}))
    check("servers create env missing", "POST", "/servers", dict(base, environment={}))
    check("servers create used allocation", "POST", "/servers", dict(base, allocation={"default": 500}))
    check("servers create deploy no node", "POST", "/servers", {k: v for k, v in dict(base, deploy={"locations": [999], "dedicated_ip": False, "port_range": []}).items() if k != "allocation"})
    check("servers create deploy invalid", "POST", "/servers", {k: v for k, v in dict(base, deploy={"locations": ["a"], "port_range": [1]}).items() if k != "allocation"})
    check("servers create (daemon offline)", "POST", "/servers", base)
    check("servers list after failed create", "GET", "/servers")
    check("servers details invalid", "PATCH", "/servers/50/details", {"name": "", "user": 999})
    check("servers details", "PATCH", "/servers/51/details", {"name": "Renamed", "user": 1, "description": "desc", "external_id": "ext-51"}, volatile=True)
    check("servers details dup external", "PATCH", "/servers/51/details", {"name": "Renamed", "user": 1, "external_id": "ext-50"})
    check("servers build invalid", "PATCH", "/servers/50/build", {"allocation": 510, "memory": "x"})
    check("servers build missing", "PATCH", "/servers/50/build", {})
    check("servers build not assigned", "PATCH", "/servers/50/build", {"allocation": 502, "memory": 1, "swap": 0, "io": 500, "cpu": 0, "disk": 1, "feature_limits": {"databases": 1, "backups": 1}})
    check("servers build remove primary", "PATCH", "/servers/50/build", {"allocation": 500, "memory": 1, "swap": 0, "io": 500, "cpu": 0, "disk": 1, "remove_allocations": [500], "feature_limits": {"databases": 1, "backups": 1}})
    check("servers build", "PATCH", "/servers/50/build", {"allocation": 500, "limits": {"memory": 640, "swap": -1, "io": 600, "cpu": 150, "disk": 2048, "threads": "0-1"}, "oom_disabled": False, "add_allocations": [502], "remove_allocations": [501], "feature_limits": {"databases": 5, "allocations": 4, "backups": 2}, "include": "allocations"}, volatile=True)
    check("servers view after build", "GET", "/servers/50?include=allocations", volatile=True)
    check("servers startup invalid", "PATCH", "/servers/50/startup", {"startup": "", "egg": 999})
    check("servers startup bad env", "PATCH", "/servers/50/startup", {"startup": "x", "environment": {"GREETING": ""}, "egg": 15, "image": "~ribbon-wings/yolk:test", "skip_scripts": False})
    check("servers startup", "PATCH", "/servers/50/startup", {"startup": "ash run.sh", "environment": {"GREETING": "yo"}, "egg": 15, "image": "~ribbon-wings/yolk:test", "skip_scripts": True}, volatile=True)
    check("servers startup egg change", "PATCH", "/servers/51/startup?include=variables", {"startup": "java -jar x.jar", "environment": {}, "egg": 15, "image": "ghcr.io/pterodactyl/yolks:java_17", "skip_scripts": False}, volatile=True)
    check("servers suspend already", "POST", "/servers/51/suspend")
    check("servers suspend (daemon offline)", "POST", "/servers/50/suspend")
    check("servers view after suspend", "GET", "/servers/50", volatile=True)
    check("servers reinstall skip scripts", "POST", "/servers/50/reinstall")
    check("servers reinstall (daemon offline)", "POST", "/servers/51/reinstall")
    check("servers databases", "GET", "/servers/50/databases")
    check("servers databases include", "GET", "/servers/50/databases?include=password,host")
    check("servers database view", "GET", "/servers/50/databases/50?include=host")
    check("servers database 404", "GET", "/servers/51/databases/50")
    check("servers database create invalid", "POST", "/servers/50/databases", {"database": "bad name", "remote": "x", "host": 999})
    check("servers database create limit", "POST", "/servers/51/databases", {"database": "x", "remote": "%", "host": 50}, volatile=True)
    check("servers delete (daemon offline)", "DELETE", "/servers/51")
    check("servers delete other segment", "DELETE", "/servers/51/whatever")
    check("servers delete force", "DELETE", "/servers/51/force")
    check("servers list after delete", "GET", "/servers")
    # Real databases on the shared MariaDB: run one panel after the other.
    def db_cycle(base):
        s, j = call(base, "POST", "/servers/50/databases?include=password", {"database": "compat", "remote": "%", "host": 50})
        dbid = (j or {}).get("attributes", {}).get("id")
        sr, _ = call(base, "POST", f"/servers/50/databases/{dbid}/reset-password")
        sd, _ = call(base, "DELETE", f"/servers/50/databases/{dbid}")
        return s, j, sr, sd
    s1, j1, s1r, s1d = db_cycle(REF)
    s2, j2, s2r, s2d = db_cycle(RX)
    probs = [] if (s1, s1r, s1d) == (s2, s2r, s2d) else [f"status ref={(s1, s1r, s1d)} rx={(s2, s2r, s2d)}"]
    probs += diff(normalize(j1, True), normalize(j2, True))
    results.append(("servers database create/reset/delete", not probs, probs))
    print(("PASS " if not probs else "FAIL ") + f"servers database create/reset/delete -> {s1},{s1r},{s1d}" + ("" if not probs else "\n      " + "\n      ".join(probs)))

    # ---------------- Ribbon additions (no Pterodactyl equivalent: checked on RX only) ----------------
    ribbon_additions()

    passed = sum(1 for _, ok, _ in results if ok)
    print(f"\n{passed}/{len(results)} passed")
    for name, ok, probs in results:
        if not ok:
            print(f"  FAIL {name}: {probs[0] if probs else ''}")
    return 0 if passed == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())
