#!/usr/bin/env python3
"""Own order, groups and the cards' data in the server list, on a real MySQL or MariaDB.

    docker run -d --name my80 -e MYSQL_ROOT_PASSWORD=root -p 127.0.0.1:3380:3306 mysql:8.0
    python3 tests/compat/server_order.py my80 3380

Same arguments as server_list.py. Two made-up nodes answer like Wings (one can be
turned off) and one port like a Minecraft server. Checks sorting and groups across
pages, saving from two places, that nobody sees or changes anybody else's order or a
server that isn't theirs, that the list without `arrange` is untouched and that nodes
get few requests. KEEP=1 leaves the panel running until Enter.
"""
import http.server
import json
import os
import socketserver
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import server_list as base  # noqa: E402

base.DB = "ribbon_server_order"
base.PORT += 1000
base.URL = f"http://127.0.0.1:{base.PORT}"
check, ribbon, User, URL, PASSWORD = base.check, base.ribbon, base.User, base.URL, base.PASSWORD
NODE_PORT = base.PORT + 1000
ICON = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
usage, asked = {1: {}, 2: {}}, {1: 0, 2: 0}
down = set()


def sql(text, db=base.DB):
    return base.sql(text, db)


def node(n):
    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_GET(self):
            asked[n] += self.path == "/api/servers"
            ok = n not in down and self.headers.get("Authorization", "").startswith("Bearer ")
            body = json.dumps([{"state": s, "is_suspended": False, "utilization": {"memory_bytes": m, "cpu_absolute": c, "disk_bytes": d, "uptime": 60000, "network": {}}, "configuration": {"uuid": u}} for u, (s, c, m, d) in usage[n].items()]).encode()
            self.send_response(200 if ok else 502)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(body if ok else b"{}")

    s = http.server.ThreadingHTTPServer(("127.0.0.1", NODE_PORT + n), Handler)
    threading.Thread(target=s.serve_forever, daemon=True).start()


def varint(n):
    out = b""
    while n >= 0x80:
        out, n = out + bytes([n & 0x7F | 0x80]), n >> 7
    return out + bytes([n])


class Minecraft(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.recv(1024)
        text = json.dumps({"version": {"name": "Paper 1.21.11"}, "players": {"online": 7, "max": 40, "sample": [{"name": "Mara", "id": str(uuid.uuid4())}]}, "favicon": ICON}).encode()
        packet = b"\0" + varint(len(text)) + text
        self.request.sendall(varint(len(packet)) + packet)


def put(user, body, path="/api/client/server-list"):
    code, _ = user.call("/sanctum/csrf-cookie")
    r = urllib.request.Request(URL + path, method="PUT", data=json.dumps(body).encode(), headers={"Accept": "application/json", "Content-Type": "application/json"})
    for c in user.jar:
        if c.name == "XSRF-TOKEN":
            r.add_header("X-XSRF-TOKEN", urllib.parse.unquote(c.value))
    try:
        with user.open(r, timeout=30) as res:
            return res.status, json.loads(res.read())
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def names(user, **q):
    items, body = user.list(**({"arrange": "saved"} | q))
    return [s["name"] for s in items or []] if items is not None else body


def sections(user, **q):
    _, body = user.list(**({"arrange": "saved"} | q))
    return [(s["name"], s["total"], len(s["servers"])) for s in body["meta"]["arrangement"]["sections"]]


def main():
    print(sql("SELECT CONCAT('--- ', VERSION());", "").strip())
    sql(f"DROP DATABASE IF EXISTS {base.DB}; CREATE DATABASE {base.DB} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;", "")
    env = os.path.join(tempfile.mkdtemp(), "panel.env")
    ribbon(env, "setup", "--path", env, "--url", URL, "--listen", f"127.0.0.1:{base.PORT}", "--db-host", "127.0.0.1", "--db-port", base.DB_PORT, "--db-name", base.DB, "--db-user", "root", "--db-password", "root")
    ribbon(env, "migrate")
    people = {}
    for name in ("zoe", "alice", "carol"):
        ribbon(env, "user:make", "--email", f"{name}@order.test", "--username", name, "--password", PASSWORD, *(["--admin"] if name == "zoe" else []))
        people[name] = int(sql(f"SELECT id FROM users WHERE username = '{name}';"))
    game = socketserver.ThreadingTCPServer(("127.0.0.1", 0), Minecraft)
    threading.Thread(target=game.serve_forever, daemon=True).start()
    for n in (1, 2):
        node(n)
        ribbon(env, "node:make", "--name", f"node{n}", "--fqdn", ("127.0.0.1", "localhost")[n - 1], "--scheme", "http", "--daemon-port", str(NODE_PORT + n), "--memory", "99999", "--disk", "99999", "--ip", f"127.0.0.{n}", "--ports", "25565")
    egg = sql("SELECT id FROM eggs WHERE name = 'Paper' LIMIT 1;").strip()
    # 120 of alice's, on both nodes; zoe has 2 and shares nothing.
    ids = {}
    rows, allocs = [], []
    for i in range(1, 123):
        owner, u, n = "alice" if i <= 120 else "zoe", str(uuid.uuid4()), 1 + i % 2
        ids[f"server {i}"] = u
        port = game.server_address[1] if i == 1 else 30000 + i
        allocs.append(f"({1000 + i}, {n}, '127.0.0.1', {port})")
        rows.append(f"('{u}', '{u[:8]}', {n}, 'server {i}', '', 0, {people[owner]}, 512, 0, 1024, 500, 0, 0, {1000 + i}, (SELECT nest_id FROM eggs WHERE id = {egg}), {egg}, 'java -jar x', 'image', 0, NOW(), NOW())")
        usage[n][u] = ("running" if i % 10 else "offline", float((i * 37) % 101) if i % 10 else 0, i * 1000, 5)
    sql(f"INSERT INTO allocations (id, node_id, ip, port) VALUES {','.join(allocs)};"
        "INSERT INTO servers (uuid, uuidShort, node_id, name, description, skip_scripts, owner_id, memory, swap, disk, io, cpu, oom_disabled, allocation_id, nest_id, egg_id, startup, image, backup_limit, created_at, updated_at) VALUES " + ",".join(rows) + ";"
        "UPDATE allocations a JOIN servers s ON s.allocation_id = a.id SET a.server_id = s.id;"
        f"INSERT INTO subusers (user_id, server_id, permissions, created_at, updated_at) SELECT {people['carol']}, id, '[\"websocket.connect\"]', NOW(), NOW() FROM servers WHERE name IN ('server 1', 'server 5', 'server 10');"
        "INSERT INTO backups (server_id, uuid, is_successful, name, ignored_files, disk, completed_at, created_at) SELECT id, UUID(), 1, 'b', '[]', 'wings', '2026-12-01 10:00:00', NOW() FROM servers WHERE name = 'server 1';"
        "INSERT INTO schedules (server_id, name, cron_day_of_week, cron_month, cron_day_of_month, cron_hour, cron_minute, is_active, is_processing, next_run_at) SELECT id, 'Nightly', '*', '*', '*', '4', '0', 1, 0, '2037-01-01 04:00:00' FROM servers WHERE name = 'server 1';"
        f"INSERT INTO activity_logs (id, event, ip, actor_type, actor_id, properties, timestamp) VALUES (9001, 'server:power.start', '1.1.1.1', 'user', {people['zoe']}, '{{}}', '2026-12-01 10:00:00'), (9002, 'server:power.stop', '1.1.1.1', 'user', {people['alice']}, '{{}}', '2026-12-02 10:00:00');"
        "INSERT INTO activity_log_subjects (activity_log_id, subject_type, subject_id) SELECT l.id, 'server', s.id FROM activity_logs l, servers s WHERE l.id > 9000 AND s.name = 'server 10';")

    panel = subprocess.Popen([base.RIBBON, "--env", env, "serve"], stdout=open(os.environ.get('PANEL_LOG', os.devnull), 'w'), stderr=subprocess.STDOUT)
    try:
        for _ in range(100):
            try:
                urllib.request.urlopen(URL + "/healthz", timeout=2)
                break
            except OSError:
                time.sleep(0.2)
        alice, carol, zoe = User("alice"), User("carol"), User("zoe")
        n = lambda *x: [f"server {i}" for i in x]
        table = "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE() AND table_name = 'ribbon_server_lists';"

        # Before anybody saved anything.
        plain = alice.list(per_page=50, page=2)
        check("the old order until something is changed", names(alice, page=2) == [s["name"] for s in plain[0]] == n(*range(51, 101)))
        check("without arrange the answer has nothing new", list(plain[1]["meta"]) == ["pagination"], plain[1]["meta"])
        check("looking makes no table", sql(table).strip() == "0")
        code, mine = alice.call("/api/client/server-list")
        check("the whole order at once", code == 200 and mine["version"] == 0 and [len(g["servers"]) for g in mine["groups"]] == [120], mine)

        # Groups.
        groups = [{"id": "fav", "name": "Favourites", "servers": [ids["server 100"], ids["server 3"], ids["server 121"], "nonsense"]}, {"id": "rest", "servers": [ids["server 7"]]}, {"id": "bots", "name": "Boți", "servers": [ids[x] for x in n(*range(20, 80))]}, {"id": "none", "name": "Empty", "servers": []}]
        code, body = put(alice, {"version": 0, "groups": groups})
        check("groups are saved", code == 200 and body["version"] == 1, body)
        check("first page: groups, then the rest", names(alice)[:5] == n(100, 3, 7, 1, 2) and len(names(alice)) == 50, names(alice))
        check("sections of page 1", sections(alice) == [("Favourites", 2, 2), ("", 58, 48)], sections(alice))
        check("sections of page 2", sections(alice, page=2) == [("", 58, 10), ("Boți", 60, 40)], sections(alice, page=2))
        check("sections of page 3", sections(alice, page=3) == [("Boți", 60, 20)], sections(alice, page=3))
        everything = names(alice) + names(alice, page=2) + names(alice, page=3)
        check("every server once", sorted(everything) == sorted(n(*range(1, 121))))
        check("a closed group takes no place", sections(alice, closed="rest") == [("Favourites", 2, 2), ("", 58, 0), ("Boți", 60, 48)], sections(alice, closed="rest"))
        check("searching keeps the groups", names(alice, search="server 10") == n(100, 10, 101, 102, 103, 104, 105, 106, 107, 108, 109), names(alice, search="server 10"))

        # Two tabs.
        code, body = put(alice, {"version": 0, "groups": []})
        check("an old copy can't overwrite a newer order", code == 409 and "Favourites" in str(alice.call("/api/client/server-list")[1]), body)
        code, body = put(alice, {"sort": "name"})
        check("picking a sort needs no version and keeps the groups", code == 200 and body == {"version": 1, "sort": "name"} and names(alice)[:4] == n(3, 100, 1, 2), (body, names(alice)[:4]))
        check("bad input is refused", [put(alice, b)[0] for b in ({"sort": "x"}, {"version": 1, "groups": [{"id": "a"}]}, {"version": 1, "groups": "x"})] == [422] * 3)

        # Usage.
        asked.update({1: 0, 2: 0})
        cpu = names(alice, arrange="cpu", closed="") + names(alice, arrange="cpu", page=2) + names(alice, arrange="cpu", page=3)
        value = lambda s: usage[1 + int(s.split()[1]) % 2][ids[s]][1]
        rest = cpu[2:60]
        check("most CPU first, across pages", [value(s) for s in rest] == sorted((value(s) for s in rest), reverse=True), [value(s) for s in rest])
        check("three pages, one request per node", max(asked.values()) <= 1, asked)
        check("biggest memory first", names(alice, arrange="memory")[2:5] == n(120, 119, 118), names(alice, arrange="memory")[:6])
        check("newest first", names(alice, arrange="newest")[:4] == n(100, 3, 120, 119), names(alice, arrange="newest")[:4])

        # Everybody has their own.
        check("carol's list is untouched", names(carol) == n(1, 5, 10) and sections(carol) == [("", 3, 3)], names(carol))
        code, body = put(carol, {"version": 0, "groups": [{"id": "x", "name": "Mine", "servers": [ids["server 10"], ids["server 2"], ids["server 121"], ids["server 5"]]}]})
        check("carol can only place her servers", code == 200 and names(carol) == n(10, 5, 1), names(carol))
        raw = sql("SELECT data FROM ribbon_server_lists l JOIN users u ON u.uuid = l.user_uuid WHERE u.username = 'carol';")
        check("others aren't even stored", ids["server 2"] not in raw and ids["server 121"] not in raw, raw)
        check("alice still has hers", names(alice, arrange="mine")[:3] == n(100, 3, 7))

        # Unshared, shared again, deleted.
        sql(f"DELETE FROM subusers WHERE server_id = (SELECT id FROM servers WHERE name = 'server 5');")
        code, seen = carol.call("/api/client/server-list")
        check("a server no longer shared is gone", names(carol) == n(10, 1) and "server 5" not in json.dumps(seen), names(carol))
        code, body = put(carol, {"version": seen["version"], "groups": [{"id": g["id"], "name": g["name"], "servers": [s["uuid"] for s in reversed(g["servers"])]} for g in seen["groups"]]})
        sql(f"INSERT INTO subusers (user_id, server_id, permissions, created_at, updated_at) SELECT {people['carol']}, id, '[\"websocket.connect\"]', NOW(), NOW() FROM servers WHERE name = 'server 5';")
        check("shared again, it is back in its place", code == 200 and names(carol) == n(10, 5, 1), names(carol))
        sql("DELETE FROM servers WHERE name = 'server 100';")
        check("a deleted server is gone", names(alice, arrange="mine")[:2] == n(3, 7))
        code, seen = alice.call("/api/client/server-list")
        put(alice, {"version": seen["version"], "groups": [{"id": g["id"], "name": g["name"], "servers": [s["uuid"] for s in g["servers"]]} for g in seen["groups"]]})
        check("and forgotten with the next save", ids["server 100"] not in sql("SELECT data FROM ribbon_server_lists;"))

        # Show all.
        code, seen = zoe.call("/api/client/server-list?type=admin-all")
        check("admins can arrange every server", sum(len(g["servers"]) for g in seen["groups"]) == 121, code)
        other = [s["uuid"] for g in seen["groups"] for s in g["servers"] if s["name"] not in n(50, 122)]
        put(zoe, {"version": 0, "groups": [{"id": "vip", "name": "VIP", "servers": [ids["server 50"], ids["server 122"]]}, {"id": "rest", "servers": other}]})
        check("in their own view of Show all", names(zoe, type="admin-all")[:3] == n(50, 122, 1) and names(zoe) == n(122, 121), names(zoe))
        code, seen = zoe.call("/api/client/server-list")
        put(zoe, {"version": seen["version"], "groups": [{"id": g["id"], "name": g["name"], "servers": [s["uuid"] for s in g["servers"]]} for g in seen["groups"]]})
        check("saving the short list keeps the others in place", names(zoe, type="admin-all")[:3] == n(50, 122, 1), names(zoe, type="admin-all")[:3])
        got = zoe.list(arrange="name", type="admin-all", include="owner")
        check("sorted inside each owner", [s["name"] for s in got[0]][:4] == n(121, 122, 1, 2) and base.owners(got[0])[:3] == ["zoe", "zoe", "alice"], [s["name"] for s in got[0]][:4])
        check("nobody but admins gets everything", carol.list(arrange="mine", type="admin-all")[0] == [] and len(json.dumps(carol.call("/api/client/server-list?type=admin-all")[1])) < 1000)

        # How the list looks is the admin's choice, for everyone.
        theme = "/api/application/theme"
        look = lambda: (carol.call("/api/ribbon/config")[1].get("look") or {}).get("servers")
        code, _ = put(alice, {"look": {"servers": "rows"}}, theme)
        check("only admins change the look", code in (401, 403) and look() is None, (code, look()))
        code, _ = put(zoe, {"look": {"servers": "details"}}, theme)
        check("and everyone gets it", code == 200 and look() == "details", (code, look()))
        put(zoe, {"look": None}, theme)

        # The cards.
        short = lambda *x: ",".join(ids[s][:8] for s in n(*x))
        asked.update({1: 0, 2: 0})
        t = time.time()
        code, body = alice.call(f"/api/client/server-list/live?servers={short(1, 5, 10, 121)}")
        took = time.time() - t
        if code != 200:
            return check("the cards load", False, body)
        one, ten = body["servers"].get(ids["server 1"][:8], {}), body["servers"].get(ids["server 10"][:8], {})
        check("a card has its state and usage", code == 200 and one["state"] == "running" and one["cpu"] == 37.0 and one["memory"] == 1000, one)
        check("the game, its version, icon and players", (one["game"], one.get("version"), one.get("icon"), one.get("players")) == ("Paper", "1.21.11", ICON, {"online": 7, "max": 40, "names": ["Mara"]}), one)
        check("the last backup and what runs next", one["backup"].startswith("2026-12-01T10:00:00") and one["next"]["name"] == "Nightly", one)
        check("who stopped it", ten["state"] == "offline" and ten["power"]["event"] == "stop" and ten["power"]["by"] == "alice", ten)
        check("no card for somebody else's server", set(body["servers"]) == {ids[s][:8] for s in n(1, 5, 10)}, list(body["servers"]))
        total = body["total"]
        check("the totals are for the whole list", (total["servers"], total["running"], total["players"], total["next"]["server"]) == (119, 108, 7, "server 1"), total)
        check(f"quick even with ports that don't answer ({took:.1f}s)", took < 3)
        code, body = carol.call(f"/api/client/server-list/live?servers={short(1, 10)}")
        text = json.dumps(body)
        check("a guest sees no backups, schedules or activity without the permission", code == 200 and all(k not in body["servers"][ids["server 1"][:8]] for k in ("backup", "next")) and "power" not in text and "Nightly" not in text and "alice" not in text, text)
        down.add(1)
        time.sleep(10.5)
        code, body = alice.call(f"/api/client/server-list/live?servers={short(1, 2)}")
        states = {s: body["servers"][ids[s][:8]]["state"] for s in n(1, 2)}
        check("a node that is down is said, not guessed", states == {"server 1": "running", "server 2": None} and body["total"]["unknown"] == 59, (states, body["total"]))
        got = names(alice, arrange="cpu", closed="fav,bots")
        check("its servers come last", all(int(s.split()[1]) % 2 for s in got[:20]) and not int(got[-1].split()[1]) % 2, got)
        check("still few requests", max(asked.values()) <= 4, asked)
        if os.environ.get("KEEP"):
            input(f"{URL}, zoe, alice or carol, {PASSWORD}. Enter to stop. ")
    finally:
        panel.terminate()
        panel.wait()
        sql(f"DROP DATABASE {base.DB};", "")
    print(f"\n{len(base.FAILED)} failed")
    return 1 if base.FAILED else 0


sys.exit(main())
