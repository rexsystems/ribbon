#!/usr/bin/env python3
"""The server list with owners (`include=owner`), on a real MySQL or MariaDB.

    docker run -d --name my80 -e MYSQL_ROOT_PASSWORD=root -p 127.0.0.1:3380:3306 mysql:8.0
    python3 tests/compat/server_list.py my80 3380

The first argument is the database's container, the second its port on 127.0.0.1.
Checks sorting and pages when an owner's servers are on two of them, searching by
owner, rows bigger than MySQL likes to sort, and that nobody but admins learns
anything about owners. Needs target/debug/ribbon (or RIBBON_BIN). KEEP=1 leaves the
panel running until Enter, to look at it in a browser.
"""
import http.cookiejar
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
RIBBON = os.environ.get("RIBBON_BIN", os.path.join(ROOT, "target/debug/ribbon"))
CONTAINER, DB_PORT = sys.argv[1], sys.argv[2]
PORT = int(DB_PORT) + 5000
URL = f"http://127.0.0.1:{PORT}"
DB = "ribbon_server_list"
PASSWORD = "ListPassword123"
FAILED = []


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:500]}]"), flush=True)
    if not ok:
        FAILED.append(name)


def sql(text, db=DB):
    cli = "$(command -v mysql || command -v mariadb) -h127.0.0.1 -uroot -proot --batch --skip-column-names " + db
    r = subprocess.run(["docker", "exec", "-i", CONTAINER, "sh", "-c", cli], input=text, text=True, capture_output=True)
    if r.returncode:
        sys.exit(r.stderr)
    return r.stdout


class User:
    def __init__(self, name):
        self.jar = http.cookiejar.CookieJar()
        self.open = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.jar)).open
        self.call("/sanctum/csrf-cookie")
        code, body = self.call("/auth/login", {"user": name, "password": PASSWORD})
        check(f"{name} signs in", code == 200, body)

    def call(self, path, body=None):
        r = urllib.request.Request(URL + path, data=None if body is None else json.dumps(body).encode(), headers={"Accept": "application/json", "Content-Type": "application/json"})
        for c in self.jar:
            if c.name == "XSRF-TOKEN":
                r.add_header("X-XSRF-TOKEN", urllib.parse.unquote(c.value))
        try:
            with self.open(r, timeout=30) as res:
                code, text = res.status, res.read()
        except urllib.error.HTTPError as e:
            code, text = e.code, e.read()
        return code, json.loads(text) if text[:1] in (b"{", b"[") else text.decode()

    def list(self, **q):
        q = {k.replace("search", "filter[*]"): v for k, v in q.items()}
        code, body = self.call("/api/client?" + urllib.parse.urlencode(q))
        if code != 200:
            return None, f"HTTP {code}: {body}"
        return [s["attributes"] for s in body["data"]], body


def ribbon(env, *args):
    r = subprocess.run([RIBBON, "--env", env, *args], text=True, capture_output=True)
    if r.returncode:
        sys.exit(f"ribbon {args[0]}: {r.stdout}{r.stderr}")


def owners(items):
    return [s.get("relationships", {}).get("owner", {}).get("attributes", {}).get("username") for s in items or []]


def main():
    print(sql("SELECT CONCAT('--- ', VERSION(), ' ', @@sql_mode);", "").strip())
    sql(f"DROP DATABASE IF EXISTS {DB}; CREATE DATABASE {DB} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;", "")
    env = os.path.join(tempfile.mkdtemp(), "panel.env")
    ribbon(env, "setup", "--path", env, "--url", URL, "--listen", f"127.0.0.1:{PORT}", "--db-host", "127.0.0.1", "--db-port", DB_PORT, "--db-name", DB, "--db-user", "root", "--db-password", "root")
    ribbon(env, "migrate")
    people = {}
    for name, first, last in (("zoe", "Zoe", "Admin"), ("carol", "Carol", "Popescu"), ("alice", "Alice", "Ionescu"), ("bob", "Bob", "100% Real")):
        ribbon(env, "user:make", "--email", f"{name}@list.test", "--username", name, "--password", PASSWORD, "--first", first, "--last", last, *(["--admin"] if name == "zoe" else []))
        people[name] = int(sql(f"SELECT id FROM users WHERE username = '{name}';"))

    sql("INSERT INTO locations (short, created_at, updated_at) VALUES ('t', NOW(), NOW());"
        "INSERT INTO nodes (uuid, public, name, location_id, fqdn, scheme, behind_proxy, maintenance_mode, memory, memory_overallocate, disk, disk_overallocate, upload_size, daemon_token_id, daemon_token, daemonListen, daemonSFTP, daemonBase, created_at, updated_at)"
        f" SELECT '{uuid.uuid4()}', 1, 'n', id, '127.0.0.1', 'http', 0, 0, 1024, 0, 1024, 0, 100, 'aaaaaaaaaaaaaaaa', 'x', 8080, 2022, '/srv', NOW(), NOW() FROM locations;")
    # Mixed up, so sorting has something to do. 65 are alice's: more than a page.
    who = (["alice"] * 13 + ["bob"] * 4 + ["zoe"] * 2 + ["carol"] * 1) * 5
    rows, allocs = [], []
    for i, name in enumerate(who, 1):
        u = str(uuid.uuid4())
        # Descriptions have no limit in the panel. MySQL gives up sorting very big rows.
        text = "'x'" if i % 2 else "REPEAT('long ', 12000)"
        allocs.append(f"({i}, 1, '10.0.0.{1 + i % 2}', {20000 + i})")
        rows.append(f"('{u}', '{u[:8]}', 1, 'server {i}', {text}, 0, {people[name]}, 512, 0, 1024, 500, 0, 0, {i}, (SELECT nest_id FROM eggs ORDER BY id LIMIT 1), (SELECT MIN(e.id) FROM eggs e), 'run', 'image', 0, NOW(), NOW())")
    sql(f"INSERT INTO allocations (id, node_id, ip, port) VALUES {','.join(allocs)};"
        "INSERT INTO servers (uuid, uuidShort, node_id, name, description, skip_scripts, owner_id, memory, swap, disk, io, cpu, oom_disabled, allocation_id, nest_id, egg_id, startup, image, backup_limit, created_at, updated_at) VALUES " + ",".join(rows) + ";"
        "UPDATE allocations SET server_id = (SELECT id FROM servers WHERE allocation_id = allocations.id);"
        # carol may also use one of alice's servers.
        f"INSERT INTO subusers (user_id, server_id, permissions, created_at, updated_at) SELECT {people['carol']}, MIN(id), '[\"websocket.connect\"]', NOW(), NOW() FROM servers WHERE owner_id = {people['alice']};")
    total = len(who)

    panel = subprocess.Popen([RIBBON, "--env", env, "serve"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            try:
                urllib.request.urlopen(URL + "/healthz", timeout=2)
                break
            except OSError:
                time.sleep(0.2)
        zoe = User("zoe")
        ask = {"type": "admin-all", "include": "owner"}
        pages = [zoe.list(**ask, per_page=50, page=p) for p in (1, 2, 3)]
        check("two full pages, then nothing", [len(p[0] or []) for p in pages] == [50, total - 50, 0], [p[1] if p[0] is None else len(p[0]) for p in pages])
        got = owners(pages[0][0]) + owners(pages[1][0])
        want = ["zoe"] * 10 + ["alice"] * 65 + ["bob"] * 20 + ["carol"] * 5
        check("your own first, then by owner's name", got == want, got)
        both = pages[0][0] or [], pages[1][0] or []
        check("an owner on two pages is on both", {"alice"} <= set(owners(both[0])) & set(owners(both[1])))
        check("every server once", len({s["uuid"] for s in both[0] + both[1]}) == total)
        meta = pages[0][1]["meta"]["pagination"] if pages[0][0] else {}
        check("the totals", (meta.get("total"), meta.get("total_pages")) == (total, 2), meta)
        first = (both[0] or [{}])[0].get("relationships", {})
        check("the owner's details", first.get("owner", {}).get("attributes", {}) .items() >= {"id": people["zoe"], "username": "zoe", "email": "zoe@list.test", "name": "Zoe Admin"}.items(), first)
        check("other relationships stay", "allocations" in first, first)
        for q, n in (("alice", 65), ("BOB@list", 20), ("Carol Popescu", 5), ("popescu", 5), ("100% r", 20), ("0% x", 0), ("nobody", 0), ("10.0.0.1", 50), (":20001", 1), ("server 7", 11)):
            items, body = zoe.list(**ask, per_page=100, search=q)
            check(f"search for {q!r} finds {n}", items is not None and len(items) == n, body if items is None else len(items))
        for t in ("admin", "owner", ""):
            items, body = zoe.list(type=t, include="owner")
            check(f"type={t or 'none'} works too", items is not None and None not in owners(items), body)
        items, body = zoe.list(type="admin-all")
        check("without include there is no owner", items is not None and set(owners(items)) == {None}, body)

        carol = User("carol")
        for t in ("", "owner", "admin", "admin-all"):
            items, body = carol.list(type=t, include="owner")
            text = json.dumps(body)
            n = {"": 6, "owner": 5}.get(t, 0)
            check(f"a normal user, type={t or 'none'}: {n} servers and no owners", items is not None and len(items) == n and set(owners(items)) <= {None} and "@list.test" not in text and "Ionescu" not in text, text)
        for q in ("alice", "alice@list.test", "Ionescu"):
            items, body = carol.list(include="owner", search=q)
            check(f"a normal user can't find servers by owner ({q})", items == [], body)
        shared = next(s for s in carol.list()[0] if not s["server_owner"])["identifier"]
        code, body = carol.call(f"/api/client/servers/{shared}?include=owner")
        check("nor see the owner on a shared server's page", code == 200 and "alice" not in json.dumps(body), body)
        if os.environ.get("KEEP"):
            input(f"{URL}, zoe or carol, {PASSWORD}. Enter to stop. ")
    finally:
        panel.terminate()
        panel.wait()
        sql(f"DROP DATABASE {DB};", "")
    print(f"\n{len(FAILED)} failed")
    return 1 if FAILED else 0


if __name__ == "__main__":
    sys.exit(main())
