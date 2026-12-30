#!/usr/bin/env python3
"""A panel that got the Lilac egg while its image was too old to run it: the next start
gives the egg and its servers the new image, and leaves everybody's own choices alone.

    python3 tests/compat/lilac_image.py my80 3380

Same arguments as server_list.py.
"""
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.request
import uuid

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import server_list as base  # noqa: E402

base.DB = "ribbon_lilac_image"
base.PORT += 3000
URL = f"http://127.0.0.1:{base.PORT}"
OLD, OWN = "ghcr.io/pterodactyl/yolks:debian", "ghcr.io/me/lilac:debian"
NEW = next(iter(json.load(open(os.path.join(base.ROOT, "crates/panel/eggs/minecraft/lilac.json")))["docker_images"].values()))


def sql(text, db=None):
    return base.sql(text, base.DB if db is None else db)


def main():
    print(sql("SELECT CONCAT('--- ', VERSION());", "").strip())
    sql(f"DROP DATABASE IF EXISTS {base.DB}; CREATE DATABASE {base.DB} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;", "")
    env = os.path.join(tempfile.mkdtemp(), "panel.env")
    base.ribbon(env, "setup", "--path", env, "--url", URL, "--listen", f"127.0.0.1:{base.PORT}", "--db-host", "127.0.0.1", "--db-port", base.DB_PORT, "--db-name", base.DB, "--db-user", "root", "--db-password", "root")
    base.ribbon(env, "migrate")
    base.ribbon(env, "user:make", "--email", "zoe@lilac.test", "--username", "zoe", "--password", base.PASSWORD, "--admin")
    base.ribbon(env, "node:make", "--name", "n", "--fqdn", "127.0.0.1", "--scheme", "http", "--memory", "9999", "--disk", "9999", "--ip", "127.0.0.1", "--ports", "25565")
    images = lambda name: json.loads(sql(f"SELECT docker_images FROM eggs WHERE name = '{name}';"))
    base.check("a new panel has the new image", list(images("Lilac").values()) == [NEW] and NEW != OLD, images("Lilac"))
    before = {"Debian": OLD, "Mine": OWN}
    sql(f"UPDATE eggs SET docker_images = '{json.dumps(before)}' WHERE name = 'Lilac';")
    rows, allocs = [], []
    for i, (egg, image) in enumerate((("Lilac", OLD), ("Lilac", OWN), ("Paper", OLD)), 1):
        u = str(uuid.uuid4())
        allocs.append(f"({1000 + i}, 1, '127.0.0.1', {30000 + i})")
        rows.append(f"('{u}', '{u[:8]}', 1, 's{i}', '', 0, 1, 512, 0, 1024, 500, 0, 0, {1000 + i}, (SELECT nest_id FROM eggs WHERE name = '{egg}' LIMIT 1), (SELECT id FROM eggs WHERE name = '{egg}' LIMIT 1), 'run', '{image}', 0, NOW(), NOW())")
    sql(f"INSERT INTO allocations (id, node_id, ip, port) VALUES {','.join(allocs)};"
        f"INSERT INTO servers (uuid, uuidShort, node_id, name, description, skip_scripts, owner_id, memory, swap, disk, io, cpu, oom_disabled, allocation_id, nest_id, egg_id, startup, image, backup_limit, created_at, updated_at) VALUES {','.join(rows)};")
    for turn in ("the first start", "the next one"):
        panel = subprocess.Popen([base.RIBBON, "--env", env, "serve"], stdout=subprocess.DEVNULL, stderr=subprocess.STDOUT)
        try:
            for _ in range(100):
                try:
                    urllib.request.urlopen(URL + "/healthz", timeout=2)
                    break
                except OSError:
                    time.sleep(0.2)
        finally:
            panel.terminate()
            panel.wait()
        base.check(f"{turn}: the egg has the new image and keeps the admin's own", images("Lilac") == {"Debian": NEW, "Mine": OWN}, images("Lilac"))
        got = sql("SELECT image FROM servers ORDER BY name;").split()
        base.check(f"{turn}: so does its server, and nobody else's", got == [NEW, OWN, OLD], got)
    print(f"{len(base.FAILED)} failed")
    sys.exit(bool(base.FAILED))


if __name__ == "__main__":
    main()
