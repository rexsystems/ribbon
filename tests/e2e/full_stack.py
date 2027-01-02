#!/usr/bin/env python3
"""Full stack end-to-end run with ONLY Ribbon: the ribbon panel and two
ribbon-wings nodes, no Pterodactyl anywhere. See README.md in this directory.

Starting from an empty database it installs the panel, creates a location,
two nodes and their allocations, starts a ribbon-wings daemon per node, imports
an egg, creates a server and drives it through its whole life: install,
start, console, files, SFTP, activity, backup + restore, schedules,
suspension, transfer to the second node and deletion. Prints a pass/fail
table at the end and exits non-zero if anything failed.
"""
import asyncio
import base64
import hashlib
import hmac
import http.cookiejar
import http.server
import json
import os
import shutil
import signal
import struct
import subprocess
import sys
import tarfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor

try:
    import paramiko
    import websockets
except ImportError:
    sys.exit("needs paramiko and websockets: python3 -m venv /tmp/rx-e2e-venv && /tmp/rx-e2e-venv/bin/pip install paramiko websockets")

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
RIBBON = os.environ.get("RIBBON_BIN", os.path.join(ROOT, "target/debug/ribbon"))
RIBBON_WINGS = os.environ.get("RIBBON_WINGS_BIN", os.path.join(ROOT, "target/release/ribbon-wings"))
WORK = os.environ.get("E2E_DIR", "/tmp/rx-e2e")
DB = os.environ.get("E2E_DB", "rx_e2e")
DB_HOST = os.environ.get("E2E_DB_HOST", "127.0.0.1")
DB_PORT = int(os.environ.get("E2E_DB_PORT", "3306"))
DB_USER = os.environ.get("E2E_DB_USER", "root")
DB_PASS = os.environ.get("E2E_DB_PASS", "root")
PANEL_PORT = int(os.environ.get("E2E_PANEL_PORT", "8103"))
PANEL = f"http://127.0.0.1:{PANEL_PORT}"
NODES = [  # (daemon port, sftp port, allocation ports)
    (8180, 2122, list(range(27100, 27106))),
    (8181, 2123, list(range(27200, 27206))),
]
IMAGE = os.environ.get("E2E_IMAGE", "~ribbon-wings/yolk:test")
INSTALL_IMAGE = os.environ.get("E2E_INSTALL_IMAGE", "alpine:3.20")
ADMIN_PW = "E2ePassword123"
# Optional S3 backups against a local SeaweedFS S3 gateway (Docker Hub image).
S3_IMAGE = os.environ.get("E2E_S3_IMAGE", "chrislusf/seaweedfs")
S3_PORT = int(os.environ.get("E2E_S3_PORT", "8333"))
S3_KEY, S3_SECRET, S3_BUCKET = "e2eaccesskey", "e2esecretkey123", "rx-backups"
PANEL_PROC = {}

RESULTS = []
PROCS = []


def check(name, ok, detail=""):
    RESULTS.append((name, bool(ok), "" if ok else str(detail)[:300]))
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:300]}]"), flush=True)
    return bool(ok)


def wait_until(fn, timeout=60, interval=0.5):
    end = time.time() + timeout
    last = None
    while time.time() < end:
        try:
            last = fn()
            if last:
                return last
        except Exception as e:  # keep polling through transient errors
            last = e
        time.sleep(interval)
    return None


# ---------------------------------------------------------------- HTTP

class Http:
    def __init__(self):
        self.jar = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.jar))
        self.key = None

    def xsrf(self):
        for c in self.jar:
            if c.name == "XSRF-TOKEN":
                return urllib.parse.unquote(c.value)
        return None

    def call(self, method, path, body=None, raw=None, key=None, session=False, ctype="application/json"):
        data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
        req = urllib.request.Request(PANEL + path, data=data, method=method)
        req.add_header("Accept", "application/json")
        if data is not None:
            req.add_header("Content-Type", ctype)
        if session:
            tok = self.xsrf()
            if tok:
                req.add_header("X-XSRF-TOKEN", tok)
        elif key or self.key:
            req.add_header("Authorization", f"Bearer {key or self.key}")
        opener = self.opener if session else urllib.request.build_opener()
        try:
            with opener.open(req, timeout=60) as r:
                status, text = r.status, r.read()
        except urllib.error.HTTPError as e:
            status, text = e.code, e.read()
        try:
            return status, (json.loads(text) if text else None)
        except ValueError:
            return status, text


def run(cmd, **kw):
    return subprocess.run(cmd, capture_output=True, text=True, **kw)


def mariadb(sql, db=""):
    args = ["mariadb", f"-h{DB_HOST}", f"-P{DB_PORT}", f"-u{DB_USER}", f"-p{DB_PASS}", "--batch", "--skip-column-names"]
    if shutil.which("mariadb") is None:
        args = ["docker", "exec", "-i", "ptero-db", "mariadb", f"-u{DB_USER}", f"-p{DB_PASS}", "--batch", "--skip-column-names"]
    if db:
        args.append(db)
    return subprocess.run(args, input=sql, capture_output=True, text=True, check=True).stdout


# ---------------------------------------------------------------- setup

def start(cmd, log, env=None):
    f = open(log, "w")
    p = subprocess.Popen(cmd, stdout=f, stderr=subprocess.STDOUT, env=env, start_new_session=True)
    PROCS.append(p)
    return p


def stop_all():
    for p in reversed(PROCS):
        if p.poll() is None:
            try:
                os.killpg(p.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
    for p in PROCS:
        try:
            p.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)


def remove_leftover_containers():
    """Remove server containers left by an earlier, interrupted run (their volumes live under WORK)."""
    ids = run(["docker", "ps", "-aq"]).stdout.split()
    for cid in ids:
        mounts = run(["docker", "inspect", "-f", "{{range .Mounts}}{{.Source}} {{end}}", cid]).stdout
        if any(m.startswith(WORK + "/") for m in mounts.split()):
            run(["docker", "rm", "-f", cid])


def install_panel():
    remove_leftover_containers()
    if os.path.isdir(WORK):
        shutil.rmtree(WORK)
    os.makedirs(WORK)
    mariadb(f"DROP DATABASE IF EXISTS {DB}; CREATE DATABASE {DB} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;")
    env_path = f"{WORK}/panel.env"
    r = run([RIBBON, "setup", "--path", env_path, "--url", PANEL, "--listen", f"127.0.0.1:{PANEL_PORT}", "--db-host", DB_HOST, "--db-port", str(DB_PORT), "--db-name", DB, "--db-user", DB_USER, "--db-password", DB_PASS, "--name", "Ribbon E2E"])
    check("install: setup writes env", r.returncode == 0 and os.path.exists(env_path), r.stderr or r.stdout)
    if "APP_KEY=base64:" not in open(env_path).read():
        r = run([RIBBON, "--env", env_path, "key:generate"])
        check("install: key:generate", r.returncode == 0, r.stderr)
    with open(env_path, "a") as f:
        f.write("\nAPP_BACKUP_DRIVER=wings\nMAIL_MAILER=log\n# Progress is asked for often.\nAPP_API_CLIENT_RATELIMIT=100000\nAPP_API_APPLICATION_RATELIMIT=100000\n")
    r = run([RIBBON, "--env", env_path, "migrate"])
    tables = mariadb("SHOW TABLES;", DB).split()
    check("install: migrate creates schema + eggs", r.returncode == 0 and "servers" in tables and int(mariadb("SELECT COUNT(*) FROM eggs;", DB)) > 0, r.stderr[-300:])
    r = run([RIBBON, "--env", env_path, "user:make", "--email", "admin@e2e.local", "--username", "admin", "--password", ADMIN_PW, "--first", "E2E", "--last", "Admin", "--admin"])
    check("install: user:make admin", r.returncode == 0, r.stderr or r.stdout)
    start_panel()
    check("panel: serving", wait_panel())


def start_panel():
    # Real environment variables win over the env file (like Laravel), so keep
    # any AWS_* of the calling shell away from the panel.
    env = {k: v for k, v in os.environ.items() if not k.startswith("AWS_")}
    PANEL_PROC["p"] = start([RIBBON, "--env", f"{WORK}/panel.env", "serve"], f"{WORK}/panel.log" if "p" not in PANEL_PROC else f"{WORK}/panel-2.log", env=env)


def wait_panel():
    return wait_until(lambda: urllib.request.urlopen(PANEL + "/healthz", timeout=2).status == 200, 30)


def restart_panel(extra_env):
    with open(f"{WORK}/panel.env", "a") as f:
        f.write("\n" + "".join(f"{k}={v}\n" for k, v in extra_env.items()))
    p = PANEL_PROC["p"]
    os.killpg(p.pid, signal.SIGTERM)
    p.wait(timeout=15)
    start_panel()
    return wait_panel()


def s3_start():
    """Start a throwaway SeaweedFS S3 gateway with SigV4 credentials and a bucket."""
    if os.environ.get("E2E_S3") == "0" or run(["docker", "image", "inspect", S3_IMAGE]).returncode != 0:
        return False
    os.makedirs(f"{WORK}/s3", exist_ok=True)
    with open(f"{WORK}/s3/s3.json", "w") as f:
        json.dump({"identities": [{"name": "e2e", "credentials": [{"accessKey": S3_KEY, "secretKey": S3_SECRET}], "actions": ["Admin", "Read", "Write", "List", "Tagging"]}]}, f)
    run(["docker", "rm", "-f", "rx-e2e-s3"])
    r = run(["docker", "run", "-d", "--name", "rx-e2e-s3", "-p", f"127.0.0.1:{S3_PORT}:8333", "-v", f"{WORK}/s3/s3.json:/etc/s3.json:ro", S3_IMAGE, "server", "-s3", "-s3.config=/etc/s3.json", "-s3.port=8333"])
    if r.returncode != 0:
        return False
    ok = wait_until(lambda: "created bucket" in run(["docker", "exec", "rx-e2e-s3", "sh", "-c", f"echo 's3.bucket.create -name {S3_BUCKET}' | weed shell"]).stdout, 60, 2)
    return bool(ok)


def s3_objects(prefix):
    r = run(["docker", "exec", "rx-e2e-s3", "sh", "-c", f"echo 'fs.ls -l /buckets/{S3_BUCKET}/{prefix}' | weed shell"])
    return r.stdout


def login(h):
    st, _ = h.call("GET", "/sanctum/csrf-cookie", session=True)
    st, body = h.call("POST", "/auth/login", {"user": "admin", "password": ADMIN_PW, "g-recaptcha-response": None}, session=True)
    check("panel: session login", st == 200 and body and body.get("data", {}).get("complete"), (st, body))
    st, body = h.call("POST", "/api/application/api-keys", {"memo": "e2e", "allowed_ips": [], "r_servers": 3, "r_nodes": 3, "r_allocations": 3, "r_users": 3, "r_locations": 3, "r_nests": 3, "r_eggs": 3, "r_database_hosts": 3, "r_server_databases": 3}, session=True)
    app_key = (body or {}).get("meta", {}).get("secret_token")
    check("panel: application API key from session", st in (200, 201) and app_key, (st, body))
    st, body = h.call("POST", "/api/client/account/api-keys", {"description": "e2e", "allowed_ips": []}, session=True)
    # Like Pterodactyl, the client key is the identifier followed by the secret.
    secret = (body or {}).get("meta", {}).get("secret_token")
    client_key = secret and body["attributes"]["identifier"] + secret
    check("panel: client API key from session", st in (200, 201) and client_key, (st, body))
    return app_key, client_key


def create_nodes(h, app):
    st, loc = h.call("POST", "/api/application/locations", {"short": "e2e", "long": "End to end"}, key=app)
    check("app api: create location", st == 201, (st, loc))
    loc_id = loc["attributes"]["id"]
    nodes = []
    for i, (port, sftp, ports) in enumerate(NODES, 1):
        st, n = h.call("POST", "/api/application/nodes", {
            "name": f"e2e-node-{i}", "location_id": loc_id, "fqdn": "127.0.0.1", "scheme": "http", "behind_proxy": False,
            "public": True, "memory": 8192, "memory_overallocate": 0, "disk": 50000, "disk_overallocate": 0,
            "upload_size": 100, "daemon_sftp": sftp, "daemon_listen": port, "daemon_base": f"{WORK}/node{i}/volumes",
        }, key=app)
        check(f"app api: create node {i}", st == 201, (st, n))
        nid = n["attributes"]["id"]
        st, _ = h.call("POST", f"/api/application/nodes/{nid}/allocations", {"ip": "127.0.0.1", "ports": [str(p) for p in ports]}, key=app)
        check(f"app api: node {i} allocations", st == 204, st)
        st, allocs = h.call("GET", f"/api/application/nodes/{nid}/allocations?per_page=100", key=app)
        nodes.append({"id": nid, "port": port, "sftp": sftp, "allocs": [a["attributes"] for a in allocs["data"]]})
    return nodes


def start_daemon(h, app, i, node):
    st, cfg = h.call("GET", f"/api/application/nodes/{node['id']}/configuration", key=app)
    check(f"node {i}: configuration from panel", st == 200 and cfg.get("token") and cfg.get("remote") == PANEL, (st, cfg))
    node["token"] = cfg["token"]
    base = f"{WORK}/node{i}"
    cfg["system"].update({
        "root_directory": f"{base}/root", "log_directory": f"{base}/logs", "data": f"{base}/volumes",
        "archive_directory": f"{base}/archives", "backup_directory": f"{base}/backups", "tmp_directory": f"{base}/tmp",
        "passwd": {"enabled": False, "directory": f"{base}/passwd"},
        "machine_id": {"enabled": False, "directory": f"{base}/machine-id"},
        "activity_send_interval": 2, "activity_send_count": 100,
        "check_permissions_on_boot": False,
        # The S3 gateway and the download server of the test run on localhost, which daemons refuse by default.
        "backups": {"restore_host_allowlist": ["127.0.0.1"]},
    })
    cfg["api"]["remote_download_allowlist"] = ["127.0.0.1"]
    for d in ("root", "logs", "volumes", "archives", "backups", "tmp"):
        os.makedirs(f"{base}/{d}", exist_ok=True)
    # YAML is a superset of JSON, so the daemon reads this as is.
    with open(f"{base}/config.yml", "w") as f:
        json.dump(cfg, f, indent=2)
    start([RIBBON_WINGS, "--config", f"{base}/config.yml"], f"{base}/daemon.log")
    online = wait_until(lambda: (h.call("GET", f"/api/application/nodes/{node['id']}/system", key=app)[1] or {}).get("online") or None, 30)
    check(f"node {i}: ribbon-wings online (panel -> daemon)", online)
    boot = wait_until(lambda: "marking installing/restoring servers as normal" in open(f"{base}/daemon.log").read(), 15)
    check(f"node {i}: daemon booted via Remote API (servers list + reset)", boot, open(f"{base}/daemon.log").read()[-400:])


class SlowFile(http.server.BaseHTTPRequestHandler):
    """/slow.bin takes about three seconds, anything else is not there."""
    def do_GET(self):
        if self.path != "/slow.bin":
            return self.send_error(404)
        self.send_response(200)
        self.send_header("Content-Length", str(30 << 20))
        self.end_headers()
        for _ in range(30):
            self.wfile.write(b"x" * (1 << 20))
            time.sleep(0.1)

    def log_message(self, *a):
        pass


def file_progress(h, client, ident, volume):
    """Compress, extract and download in the background, with archives large enough to watch."""
    files = f"/api/client/servers/{ident}/files"

    def watch(name, st, body, timeout=120):
        """Follows an operation to its end and returns it with every progress seen on the way."""
        opid = ((body or {}).get("attributes") or {}).get("id") if isinstance(body, dict) else None
        check(f"{name}: accepted at once with an id", st == 202 and opid, (st, body))
        seen, op, end = [], None, time.time() + timeout
        while opid and time.time() < end:
            st, ops = h.call("GET", f"{files}/operations", key=client)
            op = next((o["attributes"] for o in (ops or {}).get("data", []) if o["attributes"]["id"] == opid), None)
            if st != 200 or not op or op["state"] != "running":
                break
            seen.append((op["checking"], op["progress"]))
            time.sleep(0.05)
        return op or {}, seen

    def moves(seen, checking=False):
        part = [p for c, p in seen if c == checking and p is not None]
        return part == sorted(part) and len({round(p, 3) for p in part if 0 < p < 1}) >= 3

    os.makedirs(f"{volume}/big/sub", exist_ok=True)
    for i in range(4):
        with open(f"{volume}/big/sub/{i}.bin", "wb") as f:
            for _ in range(48):
                f.write(os.urandom(1 << 20))
    size = 4 * 48 << 20
    run(["chown", "-R", "--reference", volume, f"{volume}/big"])

    t = time.time()
    st, body = h.call("POST", f"{files}/compress", {"root": "/", "files": ["big"], "background": True}, key=client)
    took = time.time() - t
    op, seen = watch("compress", st, body)
    archive = op.get("result")
    check("compress: progress moves up to the size of the files", moves(seen) and op.get("total") == size, (took, op, seen[:20], len(seen)))
    check("compress: done, and names the archive", op.get("state") == "done" and archive and op["progress"] == 1 and os.path.getsize(f"{volume}/{archive}") > size * 0.9, op)
    h.call("POST", f"{files}/delete", {"root": "/", "files": ["big"]}, key=client)

    st, body = h.call("POST", f"{files}/decompress", {"root": "/", "file": archive, "background": True}, key=client)
    op, seen = watch("extract", st, body)
    check("extract: checks the size first, then extracts, and both move", moves(seen, True) and moves(seen), (op, seen[:40], len(seen)))
    check("extract: done, all files are back", op.get("state") == "done" and all(os.path.getsize(f"{volume}/big/sub/{i}.bin") == 48 << 20 for i in range(4)), op)

    # Small as an archive, but more than the server's 512 MB once extracted.
    with tarfile.open(f"{volume}/huge.tar.gz", "w:gz", compresslevel=1) as t, open("/dev/zero", "rb") as zeros:
        info = tarfile.TarInfo("huge.bin")
        info.size = 600 << 20
        t.addfile(info, zeros)
    st, body = h.call("POST", f"{files}/decompress", {"root": "/", "file": "huge.tar.gz", "background": True}, key=client)
    op, _ = watch("extract of more than fits", st, body)
    check("extract of more than fits: says so, and leaves nothing behind", op.get("state") == "failed" and "disk space" in (op.get("error") or "") and not os.path.exists(f"{volume}/huge.bin"), op)
    os.remove(f"{volume}/huge.tar.gz")

    st, body = h.call("POST", f"{files}/decompress", {"root": "/", "file": "e2e.txt", "background": True}, key=client)
    op, _ = watch("extract of a text file", st, body)
    check("extract of a text file: says that it is no archive", op.get("state") == "failed" and "kind of archive" in (op.get("error") or ""), op)

    # Pterodactyl's way: no word about the background, an answer when it is finished.
    st, body = h.call("POST", f"{files}/compress", {"root": "/", "files": ["e2e.txt"]}, key=client)
    small = (body or {}).get("attributes", {}).get("name") if isinstance(body, dict) else None
    check("compress without background: answers like Pterodactyl", st == 200 and body["object"] == "file_object" and small, (st, body))
    st, body = h.call("POST", f"{files}/decompress", {"root": "/", "file": small}, key=client)
    check("extract without background: answers like Pterodactyl", st == 204, (st, body))
    st, body = h.call("POST", f"{files}/decompress", {"root": "/", "file": "e2e.txt"}, key=client)
    check("extract without background: refuses a text file like Pterodactyl", st == 400 and "format Wings does not understand" in json.dumps(body), (st, body))
    h.call("POST", f"{files}/delete", {"root": "/", "files": ["big", archive or "x", small or "x"]}, key=client)

    web = http.server.ThreadingHTTPServer(("127.0.0.1", 0), SlowFile)
    threading.Thread(target=web.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{web.server_port}"
    st, body = h.call("POST", f"{files}/pull", {"url": f"{url}/slow.bin", "directory": "/", "background": True}, key=client)
    op, seen = watch("download", st, body)
    check("download: progress moves, done", moves(seen) and op.get("state") == "done" and op.get("result") == "slow.bin" and os.path.getsize(f"{volume}/slow.bin") == 30 << 20, (op, len(seen)))
    st, body = h.call("POST", f"{files}/pull", {"url": f"{url}/gone.bin", "directory": "/", "background": True}, key=client)
    op, _ = watch("download of nothing", st, body)
    check("download of nothing: says why", op.get("state") == "failed" and "404" in (op.get("error") or ""), op)
    st, body = h.call("POST", f"{files}/pull", {"url": f"{url}/slow.bin", "directory": "/", "filename": "b.bin"}, key=client)
    check("download without background: answers like Pterodactyl", st == 204, (st, body))
    wait_until(lambda: os.path.exists(f"{volume}/b.bin") and os.path.getsize(f"{volume}/b.bin") == 30 << 20, 20)
    h.call("POST", f"{files}/delete", {"root": "/", "files": ["slow.bin", "b.bin"]}, key=client)
    web.shutdown()

    # A copy: in the background and like Pterodactyl.
    with open(f"{volume}/world.bin", "wb") as f:
        for _ in range(100):
            f.write(os.urandom(1 << 20))
    run(["chown", "--reference", volume, f"{volume}/world.bin"])
    st, body = h.call("POST", f"{files}/copy", {"location": "/world.bin", "background": True}, key=client)
    op, seen = watch("copy", st, body)
    same = lambda a, b: run(["cmp", f"{volume}/{a}", f"{volume}/{b}"]).returncode == 0
    check("copy: done, names the copy, and it is the same file", op.get("state") == "done" and op.get("result") == "world copy.bin" and op.get("total") == 100 << 20 and same("world.bin", "world copy.bin"), (op, len(seen)))
    st, body = h.call("POST", f"{files}/copy", {"location": "/e2e.txt"}, key=client)
    check("copy without background: answers like Pterodactyl", st == 204 and same("e2e.txt", "e2e copy.txt"), (st, body))
    h.call("POST", f"{files}/delete", {"root": "/", "files": ["world.bin", "world copy.bin", "e2e copy.txt"]}, key=client)


def file_tools(h, client, ident, volume, listed):
    """Trash, the check before saving over a file, search and folder upload."""
    files = f"/api/client/servers/{ident}/files"

    def post(path, body):
        return h.call("POST", f"{files}/{path}", body, key=client)

    def put(path, data):
        os.makedirs(os.path.dirname(f"{volume}/{path}"), exist_ok=True)
        with open(f"{volume}/{path}", "wb") as f:
            f.write(data)

    def content(path):
        try:
            with open(f"{volume}/{path}", "rb") as f:
                return f.read()
        except OSError:
            return None

    def trash():
        st, r = h.call("GET", f"{files}/trash", key=client)
        return [e["attributes"] for e in r["data"]] if st == 200 and r["meta"]["supported"] else None

    # Trash.
    world = os.urandom(200_000)
    put("tools/world/level.dat", world)
    put("tools/config.yml", b"max-players: 20\n")
    run(["chown", "-R", "--reference", volume, f"{volume}/tools"])
    st, body = post("trash", {"root": "/tools", "files": ["world", "config.yml"]})
    entries = {e["path"]: e for e in trash() or []}
    check("trash: files leave the folder and are listed", st == 204 and content("tools/world/level.dat") is None and set(entries) == {"/tools/world", "/tools/config.yml"}, (st, body, entries))
    check("trash: nothing of it in the server's folder", "ribbon-trash" not in " ".join(listed()) and not run(["grep", "-rl", "max-players: 20", volume]).stdout, listed())
    put("tools/config.yml", b"new\n")
    st, body = post("trash/restore", {"entries": [e["id"] for e in entries.values()]})
    back = (body or {}).get("attributes", {}).get("files", []) if isinstance(body, dict) else []
    check("trash: restored, every byte, next to a newer file", st == 200 and sorted(back) == ["/tools/config restored.yml", "/tools/world"] and content("tools/world/level.dat") == world and content("tools/config.yml") == b"new\n" and content("tools/config restored.yml") == b"max-players: 20\n", (st, body))
    owner = os.stat(f"{volume}/tools/world/level.dat").st_uid == os.stat(volume).st_uid
    check("trash: the files still belong to the server, and the trash is empty", owner and trash() == [], trash())
    st, _ = post("delete", {"root": "/tools", "files": ["config restored.yml"]})
    check("delete: Pterodactyl's way is still for good", st == 204 and trash() == [] and content("tools/config restored.yml") is None, trash())
    post("trash", {"root": "/tools", "files": ["world"]})
    st, body = post("trash/delete", {"all": True})
    check("trash: emptied", st == 204 and trash() == [], (st, body))
    st, body = post("trash", {"root": "/", "files": ["denied.txt"]})
    check("trash: respects the egg's denylist", st == 403, (st, body))
    st, body = post("trash/restore", {"entries": ["../../secret"]})
    check("trash: takes only its own entries", st == 404, (st, body))

    # Saving over a file.
    def write(data, expect):
        return h.call("POST", f"{files}/write?file=%2Ftools%2Fconfig.yml&expect={expect}", raw=data, key=client, ctype="text/plain")
    sha = lambda b: hashlib.sha256(b).hexdigest()
    st, body = write(b"mine\n", sha(b"new\n"))
    check("editor: saves over what was opened", st == 204 and content("tools/config.yml") == b"mine\n", (st, body))
    put("tools/config.yml", b"written by the game\n")
    st, body = write(b"mine again\n", sha(b"mine\n"))
    code = body["errors"][0]["code"] if isinstance(body, dict) and body.get("errors") else None
    check("editor: refuses to save over a change", st == 409 and code == "FileChangedException" and content("tools/config.yml") == b"written by the game\n", (st, body))
    st, body = write(b"x", "none")
    check("editor: a new file doesn't replace one that is there", st == 409 and content("tools/config.yml") == b"written by the game\n", (st, body))
    os.remove(f"{volume}/tools/config.yml")
    st, body = write(b"x", sha(b"mine\n"))
    check("editor: says when the file is gone", st == 409 and content("tools/config.yml") is None, (st, body))
    st, body = write(b"needle here\n", "none")
    check("editor: a new file is saved", st == 204 and content("tools/config.yml") == b"needle here\n", (st, body))

    # Search.
    st, body = post("search", {"directory": "/", "query": "NEEDLE", "text": True})
    got = [(f["path"], [l["line"] for l in f["lines"]]) for f in body["attributes"]["files"]] if st == 200 else body
    check("search: finds text in a subfolder", got == [("/tools/config.yml", [1])], (st, got))
    st, body = post("search", {"directory": "/", "query": "denied", "text": True})
    check("search: leaves out what the egg denies", st == 200 and not any(f["path"] == "/denied.txt" for f in body["attributes"]["files"]), (st, body))

    # A folder: the names carry the subfolders.
    st, body = h.call("GET", f"{files}/upload", key=client)
    url = body["attributes"]["url"] + "&directory=%2Ftools"
    b = "x-e2e-boundary"
    parts = {"pack/a.txt": b"A", "pack/sub/deep/b.txt": b"B", "../../../../escape.txt": b"E"}
    data = b"".join(f'--{b}\r\nContent-Disposition: form-data; name="files"; filename="{n}"\r\n\r\n'.encode() + d + b"\r\n" for n, d in parts.items()) + f"--{b}--\r\n".encode()
    req = urllib.request.Request(url, data=data, method="POST", headers={"Content-Type": f"multipart/form-data; boundary={b}"})
    try:
        st = urllib.request.urlopen(req, timeout=20).status
    except urllib.error.HTTPError as e:
        st = (e.code, e.read())
    check("upload: a folder arrives with its subfolders, and stays inside the server", st == 200 and content("tools/pack/a.txt") == b"A" and content("tools/pack/sub/deep/b.txt") == b"B" and content("escape.txt") == b"E", st)
    post("delete", {"root": "/", "files": ["tools", "escape.txt"]})


def seen_while(call, running, timeout=120):
    """What `call` says, asked again and again until `running` is false."""
    seen, end = [], time.time() + timeout
    while time.time() < end:
        v = call()
        if v is not None:
            seen.append(v)
        if not running():
            break
        time.sleep(0.03)
    return seen


def grows(seen, stage):
    """The progress of that stage goes up, with something between nothing and all."""
    part = [w["progress"] for w in seen if w["stage"] == stage and w["progress"] is not None]
    return part == sorted(part) and any(0 < p < 1 for p in part)


def make_big(volume):
    """Files that take a moment; gives their checksums."""
    os.makedirs(f"{volume}/big/sub", exist_ok=True)
    for i in range(6):
        with open(f"{volume}/big/sub/{i}.bin", "wb") as f:
            for _ in range(48):
                f.write(os.urandom(1 << 20))
    run(["chown", "-R", "--reference", volume, f"{volume}/big"])
    return sums(volume)


def sums(volume):
    out = {}
    for i in range(6):
        try:
            with open(f"{volume}/big/sub/{i}.bin", "rb") as f:
                out[i] = hashlib.file_digest(f, "sha256").hexdigest()
        except OSError as e:
            out[i] = str(e)
    return out


EGG = {
    "meta": {"version": "PTDL_v2", "update_url": None},
    "exported_at": "2026-12-28T00:00:00+00:00",
    "name": "E2E Shell",
    "author": "e2e@ribbon.local",
    "description": "Tiny shell game server used by the end-to-end test",
    "features": None,
    "docker_images": {"Test": IMAGE},
    "file_denylist": ["denied.txt"],
    "startup": "ash /home/container/server.sh {{SERVER_PORT}} {{GREETING}}",
    "config": {
        "files": json.dumps({"server.properties": {"parser": "properties", "find": {"server-port": "{{server.build.default.port}}", "motd": "{{server.build.env.GREETING}}", "memory": "{{env.SERVER_MEMORY}}"}}}),
        "startup": json.dumps({"done": "Done ("}),
        "logs": "{}",
        "stop": "stop",
    },
    "scripts": {"installation": {"script": "#!/bin/ash\ncd /mnt/server\ncat > server.sh <<'EOS'\necho \"Starting test server on port $1 ($2)\"\necho \"Done (0.1s)! For help, type help\"\nwhile read -r line; do\n  if [ \"$line\" = \"stop\" ]; then echo \"Stopping server\"; exit 0; fi\n  echo \"You said: $line\"\ndone\nEOS\nprintf 'server-port=1\\nmotd=old\\nmemory=0\\n' > server.properties\necho installed > installed.txt\necho \"install finished\"\n", "container": INSTALL_IMAGE, "entrypoint": "ash"}},
    "variables": [{"name": "Greeting", "description": "A greeting", "env_variable": "GREETING", "default_value": "hello", "user_viewable": True, "user_editable": True, "rules": "required|string|max:20", "field_type": "text"}],
}


# ---------------------------------------------------------------- websocket

class Console:
    def __init__(self, h, client, ident):
        self.h, self.client, self.ident = h, client, ident
        self.ws = None
        self.error = None
        self.lines = []
        self.events = []

    async def connect(self):
        st, w = self.h.call("GET", f"/api/client/servers/{self.ident}/websocket", key=self.client)
        if st != 200:
            self.error = (st, w)
            return False
        try:
            self.ws = await websockets.connect(w["data"]["socket"], origin=PANEL, max_size=None)
        except Exception as e:
            self.error = (w["data"]["socket"], repr(e))
            return False
        await self.send("auth", [w["data"]["token"]])
        m = await self.wait(lambda m: m["event"] in ("auth success", "jwt error", "daemon error"), 10)
        self.error = m
        return m is not None and m["event"] == "auth success"

    async def send(self, event, args=None):
        await self.ws.send(json.dumps({"event": event, "args": args or []}))

    async def wait(self, pred, timeout=30):
        end = time.time() + timeout
        for m in self.events:
            if pred(m):
                self.events.remove(m)
                return m
        while time.time() < end:
            try:
                m = json.loads(await asyncio.wait_for(self.ws.recv(), timeout=max(0.1, end - time.time())))
            except (asyncio.TimeoutError, websockets.ConnectionClosed):
                break
            if m["event"] == "console output":
                self.lines.extend(m["args"])
            if m["event"] == "token expiring":
                st, w = self.h.call("GET", f"/api/client/servers/{self.ident}/websocket", key=self.client)
                await self.send("auth", [w["data"]["token"]])
            if pred(m):
                return m
            self.events.append(m)
        return None

    async def close(self):
        if self.ws:
            await self.ws.close()


def status_is(s):
    return lambda m: m["event"] == "status" and m["args"] == [s]


def output_has(text):
    return lambda m: m["event"] == "console output" and any(text in a for a in m["args"])


# ---------------------------------------------------------------- the run

async def lifecycle(h, app, client, nodes):
    node1, node2 = nodes
    st, nests = h.call("POST", "/api/application/nests", {"name": "E2E", "description": "end to end"}, key=app)
    check("app api: create nest", st in (200, 201), (st, nests))
    nest = nests["attributes"]["id"]
    st, egg = h.call("POST", f"/api/application/nests/{nest}/eggs/import", EGG, key=app)
    check("app api: import egg (PTDL_v2)", st in (200, 201), (st, egg))
    egg_id = egg["attributes"]["id"]
    st, users = h.call("GET", "/api/application/users?filter[username]=admin", key=app)
    admin_id = users["data"][0]["attributes"]["id"]

    alloc = node1["allocs"][0]
    st, srv = h.call("POST", "/api/application/servers", {
        "name": "e2e server", "user": admin_id, "egg": egg_id, "docker_image": IMAGE,
        "startup": EGG["startup"], "environment": {"GREETING": "hi-rex"},
        "limits": {"memory": 256, "swap": 0, "disk": 512, "io": 500, "cpu": 50},
        "feature_limits": {"databases": 0, "allocations": 2, "backups": 3},
        "allocation": {"default": alloc["id"]},
    }, key=app)
    check("app api: create server", st == 201, (st, srv))
    sid, uuid, ident = srv["attributes"]["id"], srv["attributes"]["uuid"], srv["attributes"]["identifier"]

    def installed():
        st, s = h.call("GET", f"/api/application/servers/{sid}", key=app)
        return s["attributes"]["container"]["installed"] in (1, True) and s["attributes"]["status"] is None
    check("install: daemon ran the egg script and reported back", wait_until(installed, 120, 1))
    row = mariadb(f"SELECT status IS NULL, installed_at IS NOT NULL FROM servers WHERE id = {sid};", DB).split()
    check("install: status cleared and installed_at set", row == ["1", "1"], row)

    con = Console(h, client, ident)
    if not check("websocket: auth with panel-signed token", await con.connect(), con.error):
        return
    await con.send("send stats")
    m = await con.wait(lambda m: m["event"] == "stats", 10)
    check("websocket: stats", m and "memory_bytes" in json.loads(m["args"][0]), m)
    st, _ = h.call("POST", f"/api/client/servers/{ident}/power", {"signal": "start"}, key=client)
    check("client api: power start", st == 204, st)
    check("server: running", await con.wait(status_is("running"), 60))
    check("console: startup output (egg done string)", await con.wait(output_has("Done (0.1s)"), 20), con.lines[-5:])
    card = wait_until(lambda: (lambda c: c if c.get("state") == "running" and c.get("memory") else None)(h.call("GET", f"/api/client/server-list/live?servers={ident}", key=client)[1]["servers"].get(ident, {})), 40, 3)
    check("server list: state and usage from the node", card and card["uptime"] > 0 and "power" not in card, card)
    st, body = h.call("GET", "/api/client?arrange=memory", key=client)
    check("server list: sorted by usage", st == 200 and body["meta"]["arrangement"]["sort"] == "memory", body)
    st, _ = h.call("POST", f"/api/client/servers/{ident}/command", {"command": "hello from api"}, key=client)
    check("client api: send command", st == 204, st)
    check("console: command echoed", await con.wait(output_has("You said: hello from api"), 15), con.lines[-5:])
    await con.send("send command", ["hello from ws"])
    check("websocket: send command", await con.wait(output_has("You said: hello from ws"), 15), con.lines[-5:])

    st, props = h.call("GET", f"/api/client/servers/{ident}/files/contents?file=%2Fserver.properties", key=client)
    want = f"server-port={alloc['port']}"
    check("egg config: server.properties rewritten by daemon (process_configuration)", isinstance(props, (bytes, str)) and want in (props.decode() if isinstance(props, bytes) else props) and "motd=hi-rex" in (props.decode() if isinstance(props, bytes) else props) and "memory=256" in (props.decode() if isinstance(props, bytes) else props), props)
    st, listing = h.call("GET", f"/api/client/servers/{ident}/files/list?directory=%2F", key=client)
    names = [f["attributes"]["name"] for f in (listing or {}).get("data", [])]
    check("files: list", st == 200 and "installed.txt" in names and "server.sh" in names, (st, names))
    st, _ = h.call("POST", f"/api/client/servers/{ident}/files/write?file=%2Fe2e.txt", raw=b"written by e2e\n", key=client, ctype="text/plain")
    check("files: write", st == 204, st)
    st, body = h.call("GET", f"/api/client/servers/{ident}/files/contents?file=%2Fe2e.txt", key=client)
    check("files: read back", st == 200 and b"written by e2e" in (body if isinstance(body, bytes) else str(body).encode()), (st, body))
    st, body = h.call("GET", f"/api/client/servers/{ident}/files/contents?file=%2Fdenied.txt", key=client)
    check("files: egg file_denylist enforced", st in (403, 400, 404) and st != 200, (st, body))

    file_progress(h, client, ident, f"{WORK}/node1/volumes/{uuid}")

    def listed():
        st, r = h.call("GET", f"/api/client/servers/{ident}/files/list?directory=%2F", key=client)
        return [f["attributes"]["name"] for f in (r or {}).get("data", [])]
    file_tools(h, client, ident, f"{WORK}/node1/volumes/{uuid}", listed)

    # SFTP through the daemon, authenticated by the panel's /api/remote/sftp/auth.
    try:
        t = paramiko.Transport(("127.0.0.1", node1["sftp"]))
        t.connect(username=f"admin.{ident}", password=ADMIN_PW)
        sftp = paramiko.SFTPClient.from_transport(t)
        names = sftp.listdir("/")
        with sftp.open("/e2e.txt") as f:
            data = f.read()
        with sftp.open("/from-sftp.txt", "w") as f:
            f.write(b"uploaded over sftp\n")
        sftp.close()
        t.close()
        check("sftp: login with panel user + list + read + write", "e2e.txt" in names and b"written by e2e" in data, names)
    except Exception as e:
        check("sftp: login with panel user + list + read + write", False, repr(e))
    try:
        t = paramiko.Transport(("127.0.0.1", node1["sftp"]))
        t.connect(username=f"admin.{ident}", password="wrong-password")
        check("sftp: wrong password refused", False, "login succeeded")
    except paramiko.AuthenticationException:
        check("sftp: wrong password refused", True)
    except Exception as e:
        check("sftp: wrong password refused", False, repr(e))

    def activity_has(*events):
        st, a = h.call("GET", f"/api/client/servers/{ident}/activity?per_page=100", key=client)
        got = {x["attributes"]["event"] for x in (a or {}).get("data", [])}
        return set(events) <= got and got
    # server:sftp.create comes from the daemon's SFTP server (sent in a batch to /api/remote/activity).
    got = wait_until(lambda: activity_has("server:sftp.create", "server:console.command"), 30, 1)
    check("activity: daemon events stored via Remote API", got, activity_has())

    # Backup + restore.
    volume = f"{WORK}/node1/volumes/{uuid}"
    big = make_big(volume)

    def work(kind):
        st, r = h.call("GET", f"/api/client/servers/{ident}/backups/progress", key=client)
        ops = [o["attributes"] for o in (r or {}).get("data", [])] if st == 200 else []
        return next((o for o in ops if o["kind"] == kind and o["backup"] == buuid and o["state"] == "running"), None)

    st, b = h.call("POST", f"/api/client/servers/{ident}/backups", {"name": "e2e backup"}, key=client)
    check("backup: create", st == 200, (st, b))
    buuid = b["attributes"]["uuid"]

    def backup_done():
        st, x = h.call("GET", f"/api/client/servers/{ident}/backups/{buuid}", key=client)
        return x["attributes"]["completed_at"] and x["attributes"]
    seen = seen_while(lambda: work("backup"), lambda: not backup_done())
    check("backup: progress goes up while the files are packed", grows(seen, "archiving"), seen[:20])
    done = wait_until(backup_done, 60, 1)
    check("backup: daemon reported completion (checksum, size)", done and done["is_successful"] and done["checksum"] and done["bytes"] > 0, done)
    st, _ = h.call("POST", f"/api/client/servers/{ident}/files/write?file=%2Fafter-backup.txt", raw=b"x", key=client, ctype="text/plain")
    st, _ = h.call("POST", f"/api/client/servers/{ident}/power", {"signal": "stop"}, key=client)
    check("server: stopped for restore", await con.wait(status_is("offline"), 30))
    st, body = h.call("POST", f"/api/client/servers/{ident}/backups/{buuid}/restore", {"truncate": True}, key=client)
    check("backup: restore started", st == 204, (st, body))

    def restored():
        row = mariadb(f"SELECT IFNULL(status, 'null') FROM servers WHERE id = {sid};", DB).strip()
        return row == "null"
    seen = seen_while(lambda: work("restore"), lambda: not restored())
    check("backup: restore tells how far it is while the server is locked", grows(seen, "restoring"), seen[:20])
    check("backup: restore finished (status cleared via Remote API)", wait_until(restored, 60, 1))
    st, listing = h.call("GET", f"/api/client/servers/{ident}/files/list?directory=%2F", key=client)
    names = [f["attributes"]["name"] for f in (listing or {}).get("data", [])]
    check("backup: restored files (truncated, backup contents back)", "e2e.txt" in names and "after-backup.txt" not in names, names)
    check("backup: every restored byte is right", sums(volume) == big, (sums(volume), big))
    st, a = h.call("GET", f"/api/client/servers/{ident}/activity?per_page=100", key=client)
    events = {x["attributes"]["event"] for x in (a or {}).get("data", [])}
    check("activity: backup complete + restore complete logged", {"server:backup.complete", "server:backup.restore-complete"} <= events, sorted(events))

    # S3 backups: presigned multipart upload, completion and restore from a presigned download.
    if s3_start():
        up = restart_panel({
            "APP_BACKUP_DRIVER": "s3", "AWS_DEFAULT_REGION": "us-east-1", "AWS_ACCESS_KEY_ID": S3_KEY,
            "AWS_SECRET_ACCESS_KEY": S3_SECRET, "AWS_BACKUPS_BUCKET": S3_BUCKET, "AWS_ENDPOINT": f"http://127.0.0.1:{S3_PORT}",
            "AWS_USE_PATH_STYLE_ENDPOINT": "true", "BACKUP_MAX_PART_SIZE": str(5 * 1024 * 1024),
        })
        check("s3: panel restarted with the S3 backup driver", up)
        st, b = h.call("POST", f"/api/client/servers/{ident}/backups", {"name": "s3 backup"}, key=client)
        check("s3: backup create", st == 200, (st, b))
        s3uuid = b["attributes"]["uuid"]
        buuid = s3uuid
        seen = seen_while(lambda: work("backup"), lambda: not backup_done())
        check("s3: progress of the upload", grows(seen, "uploading"), seen[-20:])
        done = wait_until(backup_done, 90, 1)
        check("s3: daemon uploaded parts and panel completed the multipart upload", done and done["is_successful"] and done["bytes"] > 0, done)
        row = mariadb(f"SELECT disk, upload_id IS NOT NULL FROM backups WHERE uuid = '{s3uuid}';", DB).split()
        check("s3: backup row (disk s3, upload id)", row == ["s3", "1"], row)
        listing = s3_objects(uuid)
        check("s3: object in bucket", f"{s3uuid}.tar.gz" in listing, listing[-300:])
        h.call("POST", f"/api/client/servers/{ident}/files/write?file=%2Fafter-s3.txt", raw=b"x", key=client, ctype="text/plain")
        st, body = h.call("POST", f"/api/client/servers/{ident}/backups/{s3uuid}/restore", {"truncate": True}, key=client)
        check("s3: restore started", st == 204, (st, body))
        check("s3: restore finished", wait_until(restored, 90, 1))
        st, listing = h.call("GET", f"/api/client/servers/{ident}/files/list?directory=%2F", key=client)
        names = [f["attributes"]["name"] for f in (listing or {}).get("data", [])]
        check("s3: restored files from the bucket", "e2e.txt" in names and "after-s3.txt" not in names, names)
        check("s3: every restored byte is right", sums(volume) == big, (sums(volume), big))
    else:
        print("SKIP s3 backups (no S3 image; set E2E_S3_IMAGE or pull chrislusf/seaweedfs)")

    # Schedules.
    st, _ = h.call("POST", f"/api/client/servers/{ident}/power", {"signal": "start"}, key=client)
    check("server: running again", await con.wait(status_is("running"), 60))
    await con.wait(output_has("Done (0.1s)"), 20)
    st, sch = h.call("POST", f"/api/client/servers/{ident}/schedules", {"name": "e2e", "minute": "*", "hour": "*", "day_of_month": "*", "month": "*", "day_of_week": "*", "is_active": True, "only_when_online": False}, key=client)
    check("schedule: create", st == 200, (st, sch))
    sch_id = sch["attributes"]["id"]
    st, task = h.call("POST", f"/api/client/servers/{ident}/schedules/{sch_id}/tasks", {"action": "command", "payload": "scheduled hello", "time_offset": 0}, key=client)
    check("schedule: add command task", st == 200, (st, task))
    st, _ = h.call("POST", f"/api/client/servers/{ident}/schedules/{sch_id}/execute", key=client)
    check("schedule: execute now", st == 202, st)
    check("schedule: task ran (console)", await con.wait(output_has("You said: scheduled hello"), 30), con.lines[-5:])

    # Suspension.
    st, _ = h.call("POST", f"/api/application/servers/{sid}/suspend", key=app)
    check("suspend: app api", st == 204, st)
    check("suspend: daemon stopped the server", await con.wait(status_is("offline"), 30))
    st, body = h.call("POST", f"/api/client/servers/{ident}/power", {"signal": "start"}, key=client)
    check("suspend: client power refused", st == 409, (st, body))
    try:
        t = paramiko.Transport(("127.0.0.1", node1["sftp"]))
        t.connect(username=f"admin.{ident}", password=ADMIN_PW)
        check("suspend: sftp refused", False, "login succeeded")
    except paramiko.AuthenticationException:
        check("suspend: sftp refused", True)
    except Exception as e:
        check("suspend: sftp refused", False, repr(e))
    st, _ = h.call("POST", f"/api/application/servers/{sid}/unsuspend", key=app)
    check("unsuspend: app api", st == 204, st)
    await con.close()

    guards(h, app, client, sid, ident, f"{WORK}/node1/volumes/{uuid}")

    # Transfer to node 2.
    target = node2["allocs"][0]
    st, body = h.call("POST", f"/api/application/servers/{sid}/transfer", {"node_id": node2["id"], "allocation_id": target["id"], "allocation_additional": []}, key=app)
    check("transfer: started", st in (200, 201, 202, 204), (st, body))

    def moved():
        st, s = h.call("GET", f"/api/application/servers/{sid}", key=app)
        return s["attributes"]["node"] == node2["id"] and s["attributes"]["allocation"] == target["id"]
    def moving():
        st, t = h.call("GET", f"/api/application/servers/{sid}/transfer", key=app)
        a = (t or {}).get("attributes") if st == 200 else None
        return a and a["successful"] is None and a["new_node_name"] and a["progress"]
    seen = seen_while(lambda: moving() or None, lambda: not moved())
    check("transfer: admin sees how far it is", grows(seen, "sending"), seen[:20])
    check("transfer: panel moved server to node 2 (Remote API success)", wait_until(moved, 120, 1))
    row = mariadb(f"SELECT successful FROM server_transfers WHERE server_id = {sid} ORDER BY id DESC LIMIT 1;", DB).strip()
    check("transfer: transfer row marked successful", row == "1", row)
    old_free = mariadb(f"SELECT server_id IS NULL FROM allocations WHERE id = {alloc['id']};", DB).strip()
    check("transfer: old allocation released", old_free == "1", old_free)
    node1_tok = node1["token"]

    def gone_from_node1():
        req = urllib.request.Request(f"http://127.0.0.1:{node1['port']}/api/servers/{uuid}", headers={"Authorization": f"Bearer {node1_tok}"})
        try:
            urllib.request.urlopen(req, timeout=5)
            return False
        except urllib.error.HTTPError as e:
            return e.code == 404
    check("transfer: old node deleted its copy", wait_until(gone_from_node1, 30, 1))
    st, body = h.call("GET", f"/api/client/servers/{ident}/files/contents?file=%2Fe2e.txt", key=client)
    check("transfer: every byte arrived", sums(f"{WORK}/node2/volumes/{uuid}") == big, big)
    check("transfer: files present on node 2", st == 200 and b"written by e2e" in (body if isinstance(body, bytes) else b""), (st, body))
    con = Console(h, client, ident)
    if not check("transfer: websocket on node 2", await con.connect(), con.error):
        return
    st, _ = h.call("POST", f"/api/client/servers/{ident}/power", {"signal": "start"}, key=client)
    check("transfer: server starts on node 2", await con.wait(status_is("running"), 60))
    st, props = h.call("GET", f"/api/client/servers/{ident}/files/contents?file=%2Fserver.properties", key=client)
    text = props.decode() if isinstance(props, bytes) else str(props)
    check("transfer: config rewritten for the new allocation", f"server-port={target['port']}" in text, text)
    st, _ = h.call("POST", f"/api/client/servers/{ident}/power", {"signal": "kill"}, key=client)
    await con.wait(status_is("offline"), 30)
    await con.close()

    # Delete.
    st, _ = h.call("DELETE", f"/api/application/servers/{sid}", key=app)
    check("delete: app api", st == 204, st)
    node2_tok = node2["token"]

    def gone_from_node2():
        req = urllib.request.Request(f"http://127.0.0.1:{node2['port']}/api/servers/{uuid}", headers={"Authorization": f"Bearer {node2_tok}"})
        try:
            urllib.request.urlopen(req, timeout=5)
            return False
        except urllib.error.HTTPError as e:
            return e.code == 404
    check("delete: daemon removed the server", wait_until(gone_from_node2, 30, 1))
    left = mariadb(f"SELECT COUNT(*) FROM servers WHERE id = {sid};", DB).strip()
    check("delete: panel row gone", left == "0", left)


def at_once(n, call):
    """`call(i)` n times at the same moment: the status codes, sorted."""
    line = threading.Barrier(n)

    def one(i):
        line.wait()
        return call(i)[0]
    with ThreadPoolExecutor(n) as pool:
        return sorted(pool.map(one, range(n)))


def totp(secret, step):
    key = base64.b32decode(secret + "=" * (-len(secret) % 8))
    d = hmac.new(key, struct.pack(">Q", step), hashlib.sha1).digest()
    at = d[19] & 15
    return f"{(struct.unpack('>I', d[at:at + 4])[0] & 0x7FFFFFFF) % 1000000:06d}"


def guards(h, app, client, sid, ident, volume):
    """Limits that hold when many ask at once, and work that a restart doesn't lose."""
    base = f"/api/client/servers/{ident}"

    # API keys for some addresses only; these requests come from 127.0.0.1.
    for ips, works in ((["127.0.0.1-127.0.0.9"], 200), (["127.0.0.*"], 200), (["127.0.0.0/8"], 200), (["10.0.0.1-10.0.0.9"], 403)):
        st, body = h.call("POST", "/api/client/account/api-keys", {"description": "ips", "allowed_ips": ips}, session=True)
        key = body["attributes"]["identifier"] + body["meta"]["secret_token"]
        st, _ = h.call("GET", "/api/client", key=key)
        check(f"api key for {ips[0]}: {works}", st == works, st)
        h.call("DELETE", f"/api/client/account/api-keys/{body['attributes']['identifier']}", session=True)

    # A two-factor code signs in once.
    def sign_in():
        u = Http()
        u.call("GET", "/sanctum/csrf-cookie", session=True)
        return u, u.call("POST", "/auth/login", {"user": "twofactor", "password": ADMIN_PW}, session=True)[1]["data"]
    h.call("POST", "/api/application/users", {"username": "twofactor", "email": "twofactor@e2e.local", "first_name": "T", "last_name": "F", "password": ADMIN_PW}, key=app)
    u, _ = sign_in()
    secret = u.call("GET", "/api/client/account/two-factor", session=True)[1]["data"]["secret"]
    now = int(time.time()) // 30
    st, _ = u.call("POST", "/api/client/account/two-factor", {"code": totp(secret, now), "password": ADMIN_PW}, session=True)
    check("two-factor: turned on", st == 200, st)
    both = [sign_in() for _ in range(2)]
    code = totp(secret, int(time.time()) // 30)
    got = at_once(2, lambda i: both[i][0].call("POST", "/auth/login/checkpoint", {"confirmation_token": both[i][1]["confirmation_token"], "authentication_code": code}, session=True))
    check("two-factor: one code, one sign-in", got == [200, 400], got)
    v, data = sign_in()
    st, _ = v.call("POST", "/auth/login/checkpoint", {"confirmation_token": data["confirmation_token"], "authentication_code": totp(secret, int(time.time()) // 30 + 1)}, session=True)
    check("two-factor: the next code works", st == 200, st)

    # One more backup fits, and five are asked for.
    have = int(mariadb(f"SELECT COUNT(*) FROM backups WHERE server_id = {sid} AND deleted_at IS NULL AND (completed_at IS NULL OR is_successful = 1);", DB))
    mariadb(f"UPDATE servers SET backup_limit = {have + 1} WHERE id = {sid}; UPDATE backups SET created_at = created_at - INTERVAL 1 DAY WHERE server_id = {sid};", DB)
    got = at_once(3, lambda i: Http().call("POST", f"{base}/backups", {"name": f"at once {i}"}, key=client))
    now_has = int(mariadb(f"SELECT COUNT(*) FROM backups WHERE server_id = {sid} AND deleted_at IS NULL AND (completed_at IS NULL OR is_successful = 1);", DB))
    check("limits: backups asked for at once", now_has <= have + 1, (got, have, now_has))

    # Named pipes: nothing waits for their other end.
    pipe = os.path.join(volume, "pipe")
    os.mkfifo(pipe)
    os.chown(pipe, os.stat(volume).st_uid, os.stat(volume).st_gid)
    began = time.time()
    got = at_once(20, lambda i: Http().call("POST", f"{base}/files/copy", {"location": "/pipe"}, key=client))
    check("named pipe: copying is refused at once", 200 not in got and 204 not in got and time.time() - began < 15, (got, time.time() - began))
    os.remove(pipe)

    # The panel restarts while a schedule waits for its second task.
    st, body = h.call("POST", f"{base}/schedules", {"name": "restart", "is_active": True, "only_when_online": False, "minute": "0", "hour": "0", "day_of_month": "1", "month": "1", "day_of_week": "*"}, key=client)
    sch = body["attributes"]["id"]
    for offset in (0, 12):
        h.call("POST", f"{base}/schedules/{sch}/tasks", {"action": "power", "payload": "kill", "time_offset": offset, "continue_on_failure": True}, key=client)
    st, _ = h.call("POST", f"{base}/schedules/{sch}/execute", key=client)
    row = lambda: mariadb(f"SELECT is_processing, (SELECT GROUP_CONCAT(is_queued ORDER BY sequence_id) FROM tasks WHERE schedule_id = {sch}) FROM schedules WHERE id = {sch};", DB).split()
    check("schedule: waits for its second task", st in (202, 204) and row() == ["1", "0,1"], (st, row()))
    restart_panel({})
    check("schedule: still waits after a restart", row() == ["1", "0,1"], row())
    check("schedule: goes on and finishes", wait_until(lambda: row() == ["0", "0,0"] or None, 40, 1), row())


def main():
    for b in (RIBBON, RIBBON_WINGS):
        if not os.path.exists(b):
            sys.exit(f"missing binary {b}")
    try:
        install_panel()
        h = Http()
        app, client = login(h)
        nodes = create_nodes(h, app)
        for i, n in enumerate(nodes, 1):
            start_daemon(h, app, i, n)
        asyncio.run(lifecycle(h, app, client, nodes))
    except Exception as e:
        import traceback
        traceback.print_exc()
        check("run finished without an exception", False, repr(e))
    finally:
        if os.environ.get("E2E_KEEP"):
            input("E2E_KEEP set: panel and daemons still running, press Enter to stop them ")
        stop_all()
        run(["docker", "rm", "-f", "rx-e2e-s3"])
        if not os.environ.get("E2E_KEEP"):
            remove_leftover_containers()
    ok = sum(1 for r in RESULTS if r[1])
    width = max(len(r[0]) for r in RESULTS)
    print("\n" + "=" * (width + 12))
    for name, passed, detail in RESULTS:
        print(f"{'PASS' if passed else 'FAIL'}  {name.ljust(width)}" + (f"  {detail}" if detail else ""))
    print(f"\n{ok}/{len(RESULTS)} passed   (logs in {WORK})")
    sys.exit(0 if ok == len(RESULTS) else 1)


if __name__ == "__main__":
    main()
