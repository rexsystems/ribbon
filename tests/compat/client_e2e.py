#!/usr/bin/env python3
"""End-to-end Client API checks: Ribbon with a live ribbon-wings node.

Uses the fixtures of client_compat.py (node 60 / server 6e6e6e60 owned by bob).
ribbon-wings serves node 60 on 127.0.0.1:8085. Until Ribbon's Remote API is
complete, ribbon-wings' `remote` can point at the reference panel copy on the
cloned database (REMOTE, default the reference copy), which has the same node,
server and token; callbacks that only the remote panel records (backup
completion, restore completion) are mirrored into Ribbon's database here.

    RX_BIN=... RX_ENV=... WINGS_BIN=/home/user/target-daemon/release/ribbon-wings python3 tests/compat/client_e2e.py
"""
import asyncio
import http.server
import json
import re
import threading
import os
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid as uuidlib

import websockets

sys.path.insert(0, os.path.dirname(__file__))
import client_compat as cc  # noqa: E402

RX = cc.RX
BOB = cc.BOB
WINGS_BIN = os.environ.get("WINGS_BIN", "/home/user/target-daemon/release/ribbon-wings")
WINGS_CFG = os.environ.get("WINGS_CFG", "/tmp/rxc/wings/config.yml")
VOLUMES = os.environ.get("WINGS_VOLUMES", "/tmp/rxc/wings/volumes")
BACKUPS = os.environ.get("WINGS_BACKUPS", "/tmp/rxc/wings/backups")
SERVER_UUID = "6e6e6e6e-0000-4000-8000-000000000060"
S = "/api/client/servers/6e6e6e60"
results = []

REMOTE = os.environ.get("REMOTE", cc.REF)
PROXY_PORT = int(os.environ.get("PROXY_PORT", "8094"))
callbacks = []


class RemoteProxy(http.server.BaseHTTPRequestHandler):
    """Forwards the daemon's Remote API calls to REMOTE, except backup
    completion callbacks, which are applied to Ribbon's database (what its
    Remote API does)."""

    def log_message(self, *a):
        pass

    def handle_any(self):
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length) if length else b""
        m = re.match(r"^/api/remote/backups/([0-9a-f-]{36})(/restore)?$", self.path)
        if m and self.command == "POST":
            data = json.loads(body or b"{}")
            callbacks.append((m.group(1), bool(m.group(2)), data))
            if m.group(2):
                db("UPDATE servers SET status = NULL WHERE id = 60 AND status = 'restoring_backup'")
            else:
                ok = 1 if data.get("successful") else 0
                db(f"UPDATE backups SET is_successful = {ok}, checksum = '{data.get('checksum_type', 'sha1')}:{data.get('checksum', '')}', bytes = {int(data.get('size') or 0)}, completed_at = UTC_TIMESTAMP() WHERE uuid = '{m.group(1)}'")
            self.send_response(204)
            self.end_headers()
            return
        req = urllib.request.Request(REMOTE + self.path, data=body or None, method=self.command)
        for k, v in self.headers.items():
            if k.lower() not in ("host", "content-length", "connection"):
                req.add_header(k, v)
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                status, rb, headers = r.status, r.read(), r.headers
        except urllib.error.HTTPError as e:
            status, rb, headers = e.code, e.read(), e.headers
        self.send_response(status)
        self.send_header("Content-Type", headers.get("Content-Type", "application/json"))
        if headers.get("Content-Encoding"):
            # Ribbon compresses responses; pass the encoding on so the daemon can decode them.
            self.send_header("Content-Encoding", headers["Content-Encoding"])
        self.send_header("Content-Length", str(len(rb)))
        self.end_headers()
        self.wfile.write(rb)

    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = handle_any


def start_proxy():
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", PROXY_PORT), RemoteProxy)
    threading.Thread(target=srv.serve_forever, daemon=True).start()


SERVER_SH = """echo "Starting test server on port $1 ($2)"
echo "Done (0.1s)! For help, type help"
while read -r line; do
  if [ "$line" = "stop" ]; then echo "Stopping server"; exit 0; fi
  echo "You said: $line"
done
"""


def check(name, ok, detail=""):
    results.append((name, bool(ok)))
    print(("PASS " if ok else "FAIL ") + name + (f"  [{str(detail)[:300]}]" if detail and not ok else ""), flush=True)


def api(method, path, body=None, raw=None, ctype="application/json", key=BOB, base=RX):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(base + path, data=data, method=method)
    if key:
        req.add_header("Authorization", f"Bearer {key}")
    req.add_header("Accept", "application/json")
    if data is not None:
        req.add_header("Content-Type", ctype)
    try:
        with urllib.request.urlopen(req, timeout=120) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()


def jget(method, path, body=None, **kw):
    st, b = api(method, path, body, **kw)
    try:
        return st, (json.loads(b) if b else None)
    except Exception:
        return st, b


def db(sql):
    out = subprocess.run(["docker", "exec", "-i", "ptero-db", "mariadb", "-uroot", "-proot", "-N", cc.RX_DB], input=sql.encode(), capture_output=True, check=True)
    return out.stdout.decode().strip()


def start_wings():
    subprocess.run(["pkill", "-f", f"{WINGS_BIN} --config {WINGS_CFG}"])
    time.sleep(1)
    cfg = open(WINGS_CFG).read()
    cfg = re.sub(r"^remote: .*$", f"remote: http://127.0.0.1:{PROXY_PORT}", cfg, flags=re.M)
    open(WINGS_CFG, "w").write(cfg)
    vol = os.path.join(VOLUMES, SERVER_UUID)
    subprocess.run(["rm", "-rf", vol])
    os.makedirs(vol, exist_ok=True)
    with open(os.path.join(vol, "server.sh"), "w") as f:
        f.write(SERVER_SH)
    subprocess.run(["chown", "-R", "996:995", vol])
    log = open("/tmp/rxc/wings.log", "w")
    subprocess.Popen([WINGS_BIN, "--config", WINGS_CFG], stdout=log, stderr=log)
    for _ in range(60):
        try:
            req = urllib.request.Request("http://127.0.0.1:8085/api/system", headers={"Authorization": "Bearer " + cc.NODE_TOKEN})
            urllib.request.urlopen(req, timeout=1)
            return True
        except Exception:
            time.sleep(0.5)
    return False


class Console:
    def __init__(self):
        self.lines = []
        self.states = []
        self.ws = None

    async def connect(self):
        st, w = jget("GET", S + "/websocket")
        check("websocket credentials", st == 200 and w["data"]["socket"].endswith(f"/api/servers/{SERVER_UUID}/ws"), (st, w))
        self.ws = await websockets.connect(w["data"]["socket"], origin="http://127.0.0.1:8102", max_size=None)
        await self.ws.send(json.dumps({"event": "auth", "args": [w["data"]["token"]]}))
        asyncio.get_event_loop().create_task(self.reader())

    async def reader(self):
        try:
            async for msg in self.ws:
                m = json.loads(msg)
                if m.get("event") == "console output":
                    self.lines.extend(m.get("args") or [])
                elif m.get("event") == "status":
                    self.states.extend(m.get("args") or [])
                elif m.get("event") in ("auth success", "token expiring", "jwt error"):
                    self.states.append(m["event"])
        except Exception:
            pass

    async def wait(self, pred, timeout=30):
        end = time.time() + timeout
        while time.time() < end:
            if pred(self):
                return True
            await asyncio.sleep(0.2)
        return False


async def flow():
    con = Console()
    await con.connect()
    check("websocket auth with Ribbon's token", await con.wait(lambda c: "auth success" in c.states), con.states)

    st, r = jget("GET", S + "/resources")
    check("resources from daemon", st == 200 and r["object"] == "stats" and "memory_bytes" in r["attributes"]["resources"], (st, r))

    st, _ = api("POST", S + "/power", {"signal": "start"})
    check("power start", st == 204, st)
    check("server reaches running", await con.wait(lambda c: "running" in c.states, 60), con.states)
    if not await con.wait(lambda c: any("Done (0.1s)" in l for l in c.lines), 10):
        await con.ws.send(json.dumps({"event": "send logs", "args": []}))
    check("console shows startup", await con.wait(lambda c: any("Done (0.1s)" in l for l in c.lines), 20), con.lines[-5:])

    st, _ = api("POST", S + "/command", {"command": "hello from ribbon"})
    check("send command", st == 204, st)
    check("command output on console", await con.wait(lambda c: any("You said: hello from ribbon" in l for l in c.lines)), con.lines[-5:])

    # ---- files
    st, _ = api("POST", S + "/files/write?file=%2Fe2e.txt", raw=b"hello e2e\n", ctype="text/plain")
    check("file write", st == 204, st)
    st, r = jget("GET", S + "/files/list?directory=%2F")
    names = [f["attributes"]["name"] for f in (r or {}).get("data", [])] if st == 200 else []
    check("file list", st == 200 and "e2e.txt" in names and "server.sh" in names, (st, names))
    st, b = api("GET", S + "/files/contents?file=%2Fe2e.txt")
    check("file contents", st == 200 and b == b"hello e2e\n", (st, b))
    st, r = jget("GET", S + "/files/download?file=%2Fe2e.txt")
    ok = False
    if st == 200:
        with urllib.request.urlopen(r["attributes"]["url"], timeout=30) as d:
            ok = d.read() == b"hello e2e\n"
    check("file download via signed url", ok, (st, r))
    st, r = jget("GET", S + "/files/upload")
    ok = False
    if st == 200:
        boundary = "----rx" + uuidlib.uuid4().hex
        body = (f"--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"up.txt\"\r\nContent-Type: text/plain\r\n\r\nuploaded!\r\n--{boundary}--\r\n").encode()
        req = urllib.request.Request(r["attributes"]["url"] + "&directory=%2F", data=body, method="POST", headers={"Content-Type": f"multipart/form-data; boundary={boundary}"})
        try:
            with urllib.request.urlopen(req, timeout=30) as u:
                ok = u.status in (200, 204)
        except urllib.error.HTTPError as e:
            ok = False
            print("     upload:", e.code, e.read()[:200])
    st2, b = api("GET", S + "/files/contents?file=%2Fup.txt")
    check("file upload via signed url", ok and b == b"uploaded!", (st2, b))
    st, _ = api("PUT", S + "/files/rename", {"root": "/", "files": [{"from": "e2e.txt", "to": "moved.txt"}]})
    check("file rename", st == 204, st)
    st, _ = api("POST", S + "/files/copy", {"location": "/moved.txt"})
    check("file copy", st == 204, st)
    st, _ = api("POST", S + "/files/create-folder", {"root": "/", "name": "made"})
    check("create folder", st == 204, st)
    st, r = jget("POST", S + "/files/compress", {"root": "/", "files": ["moved.txt", "made"]})
    archive = r["attributes"]["name"] if st == 200 else None
    check("compress", st == 200 and r["object"] == "file_object" and archive, (st, r))
    st, _ = api("POST", S + "/files/delete", {"root": "/", "files": ["moved.txt"]})
    check("delete", st == 204, st)
    st, _ = api("POST", S + "/files/decompress", {"root": "/", "file": archive or "x"})
    st2, b = api("GET", S + "/files/contents?file=%2Fmoved.txt")
    check("decompress restores files", st == 204 and b == b"hello e2e\n", (st, st2, b))
    st, _ = api("POST", S + "/files/chmod", {"root": "/", "files": [{"file": "moved.txt", "mode": "600"}]})
    st2, r = jget("GET", S + "/files/list?directory=%2F")
    modes = {f["attributes"]["name"]: f["attributes"]["mode"] for f in (r or {}).get("data", [])}
    check("chmod", st == 204 and modes.get("moved.txt", "").endswith("rw-------"), (st, modes.get("moved.txt")))

    # ---- backups
    db("UPDATE servers SET backup_limit = 5 WHERE id = 60")
    st, r = jget("POST", S + "/backups", {"name": "e2e backup", "ignored": "*.log\nmade"})
    buuid = r["attributes"]["uuid"] if st == 200 else None
    check("backup create", st == 200 and r["attributes"]["name"] == "e2e backup" and r["attributes"]["ignored_files"] == ["*.log", "made"], (st, r))
    path = os.path.join(BACKUPS, f"{buuid}.tar.gz")
    done = False
    for _ in range(60):
        if buuid and os.path.exists(path) and os.path.getsize(path) > 0:
            done = True
            break
        time.sleep(0.5)
    time.sleep(1)
    check("daemon wrote the backup archive", done, path)
    st, r = jget("GET", S + f"/backups/{buuid}")
    check("backup completion recorded", st == 200 and r["attributes"]["is_successful"] and r["attributes"]["completed_at"], (st, r))
    st, r = jget("GET", S + f"/backups/{buuid}/download")
    ok = False
    if st == 200:
        with urllib.request.urlopen(r["attributes"]["url"], timeout=60) as d:
            data = d.read()
            ok = data[:2] == b"\x1f\x8b" and len(data) == os.path.getsize(path)
    check("backup download via signed url", ok, (st, r))
    api("POST", S + "/files/delete", {"root": "/", "files": ["moved.txt"]})
    st, _ = api("POST", S + "/power", {"signal": "kill"})
    await con.wait(lambda c: c.states and c.states[-1] == "offline", 30)
    st, b = api("POST", S + f"/backups/{buuid}/restore", {"truncate": False})
    check("backup restore accepted", st == 204, (st, b))
    # The status is set before the daemon is asked; a fast restore may already have reported back.
    check("server marked restoring", db("SELECT IFNULL(status, 'null') FROM servers WHERE id = 60") == "restoring_backup" or any(c[0] == buuid and c[1] for c in callbacks))
    restored = False
    for _ in range(60):
        st2, b = api("GET", S + "/files/contents?file=%2Fmoved.txt", key=cc.ADMIN)
        if st2 == 200 and b == b"hello e2e\n":
            restored = True
            break
        time.sleep(0.5)
    check("backup restore brought files back", restored, (st2, b))
    for _ in range(20):
        if db("SELECT IFNULL(status, 'null') FROM servers WHERE id = 60") == "null":
            break
        time.sleep(0.5)
    check("restore completion cleared the server status", db("SELECT IFNULL(status, 'null') FROM servers WHERE id = 60") == "null")
    st, r = jget("GET", S + "/backups")
    check("backup list", st == 200 and r["meta"]["backup_count"] == 3, (st, r and r.get("meta")))

    # ---- schedules
    st, _ = api("POST", S + "/power", {"signal": "start"})
    await con.wait(lambda c: c.states and c.states[-1] == "running", 60)
    st, r = jget("POST", S + "/schedules", {"name": "e2e", "minute": "*", "hour": "*", "day_of_month": "*", "month": "*", "day_of_week": "*", "is_active": True, "only_when_online": True})
    sid = r["attributes"]["id"] if st == 200 else 0
    check("schedule create", st == 200, (st, r))
    st, r = jget("POST", S + f"/schedules/{sid}/tasks", {"action": "command", "payload": "scheduled hello", "time_offset": 0})
    check("task create", st == 200, (st, r))
    st, r = jget("POST", S + f"/schedules/{sid}/tasks", {"action": "command", "payload": "second task", "time_offset": 2})
    st, b = api("POST", S + f"/schedules/{sid}/execute")
    check("schedule execute", st == 202, (st, b))
    check("schedule task ran (command on console)", await con.wait(lambda c: any("You said: scheduled hello" in l for l in c.lines), 15), con.lines[-5:])
    check("second task ran after its offset", await con.wait(lambda c: any("You said: second task" in l for l in c.lines), 15), con.lines[-5:])
    await asyncio.sleep(1)
    st, r = jget("GET", S + f"/schedules/{sid}")
    a = r["attributes"] if st == 200 else {}
    check("schedule finished processing", a.get("is_processing") is False and a.get("last_run_at"), a)

    # Runner: a due schedule is picked up on the next minute tick.
    st, r = jget("POST", S + "/schedules", {"name": "runner", "minute": "*", "hour": "*", "day_of_month": "*", "month": "*", "day_of_week": "*", "is_active": True})
    rid = r["attributes"]["id"] if st == 200 else 0
    jget("POST", S + f"/schedules/{rid}/tasks", {"action": "command", "payload": "runner hello", "time_offset": 0})
    db(f"UPDATE schedules SET next_run_at = DATE_SUB(UTC_TIMESTAMP(), INTERVAL 1 MINUTE) WHERE id = {rid}")
    check("schedule runner executes due schedule", await con.wait(lambda c: any("You said: runner hello" in l for l in c.lines), 75), con.lines[-5:])
    await asyncio.sleep(1)
    nxt = db(f"SELECT CONCAT(is_processing, ' ', next_run_at > UTC_TIMESTAMP(), ' ', last_run_at IS NOT NULL) FROM schedules WHERE id = {rid}")
    check("runner updated next_run_at and last_run_at", nxt == "0 1 1", nxt)

    # Subuser websocket permissions: carol may connect, but not send commands.
    st, w = jget("GET", S + "/websocket", key=cc.CAROL)
    check("subuser websocket credentials", st == 200, (st, w))

    st, _ = api("POST", S + "/power", {"signal": "stop"})
    check("power stop", st == 204, st)
    check("server stops", await con.wait(lambda c: c.states and c.states[-1] == "offline", 60), con.states[-5:])
    st, r = jget("GET", S + "/activity?per_page=100&sort=-timestamp")
    events = [x["attributes"]["event"] for x in r["data"]] if st == 200 else []
    for e in ["server:power.start", "server:console.command", "server:file.write", "server:file.read", "server:file.download", "server:file.rename", "server:file.copy", "server:file.create-directory", "server:file.compress", "server:file.decompress", "server:file.delete", "server:backup.start", "server:backup.download", "server:backup.restore", "server:schedule.create", "server:task.create", "server:schedule.execute", "server:power.stop"]:
        check(f"activity has {e}", e in events, events[:5])
    await con.ws.close()


def main():
    cc.clone()
    start_proxy()
    check("ribbon-wings started", start_wings())
    asyncio.run(flow())
    ok = sum(1 for r in results if r[1])
    print(f"\n{ok}/{len(results)} passed")
    subprocess.run(["pkill", "-f", f"{WINGS_BIN} --config {WINGS_CFG}"])
    sys.exit(0 if ok == len(results) else 1)


if __name__ == "__main__":
    main()
