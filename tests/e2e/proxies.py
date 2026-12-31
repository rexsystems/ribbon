#!/usr/bin/env python3
"""The version changer on a proxy, with the real downloads and images: one server goes
from Velocity to BungeeCord to Lilac and back, starts after every switch, answers a
Minecraft ping on its own port and stops. Needs what full_stack.py needs, and the internet.

    sudo -E python tests/e2e/proxies.py
"""
import json
import os
import socket
import struct
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import full_stack as fs
from full_stack import DB, WORK, check, mariadb, run, wait_until

NAMES = {"velocity": "Velocity", "bungeecord": "BungeeCord", "lilac": "Lilac"}


def ping(container, port):
    """The server list ping, through the port Docker publishes: what the proxy calls itself, or None."""
    def varint(n):
        out = b""
        while True:
            out += bytes([n & 0x7F | (0x80 if n > 0x7F else 0)])
            n >>= 7
            if not n:
                return out

    def packet(data):
        return varint(len(data)) + data

    # A node publishes 127.0.0.1 on its Docker interface, like Wings.
    ports = json.loads(run(["docker", "inspect", "-f", "{{json .NetworkSettings.Ports}}", container]).stdout or "{}")
    host = next((b["HostIp"] for b in (ports.get(f"{port}/tcp") or []) if b["HostPort"] == str(port)), None)
    if not host:
        return None
    try:
        with socket.create_connection((host, port), 3) as s:
            s.settimeout(3)
            s.sendall(packet(b"\x00" + varint(774) + packet(b"localhost") + struct.pack(">H", port) + b"\x01") + packet(b"\x00"))
            f = s.makefile("rb")

            def read():
                n = i = 0
                while True:
                    b = f.read(1)[0]
                    n |= (b & 0x7F) << i
                    i += 7
                    if not b & 0x80:
                        return n
            read(), read()
            return json.loads(f.read(read()))
    except (OSError, IndexError, ValueError):
        return None


class Proxy:
    def __init__(self, h, app, client, node):
        self.h, self.app, self.client, self.alloc = h, app, client, node["allocs"][0]
        egg = int(mariadb("SELECT id FROM eggs WHERE name = 'Velocity' ORDER BY id LIMIT 1;", DB))
        startup = mariadb(f"SELECT startup FROM eggs WHERE id = {egg};", DB).strip()
        admin = int(mariadb("SELECT id FROM users WHERE username = 'admin';", DB))
        st, srv = h.call("POST", "/api/application/servers", {
            "name": "proxy", "user": admin, "egg": egg, "docker_image": "ghcr.io/pelican-eggs/yolks:java_21", "startup": startup,
            "environment": {"VELOCITY_VERSION": "latest", "SERVER_JARFILE": "velocity.jar", "BUILD_NUMBER": "latest"},
            "limits": {"memory": 1024, "swap": 0, "disk": 2048, "io": 500, "cpu": 0}, "feature_limits": {"databases": 0, "allocations": 1, "backups": 0},
            "allocation": {"default": self.alloc["id"]}, "skip_scripts": True,
        }, key=app)
        check("a server with the Velocity egg", st == 201, (st, srv))
        self.id, self.ident = srv["attributes"]["id"], srv["attributes"]["identifier"]
        self.volume = f"{WORK}/node1/volumes/{srv['attributes']['uuid']}"
        check("it is installed", wait_until(lambda: self.row()[3] == "NULL", 180, 1), self.row())

    def api(self, method, path, body=None, key=None):
        return self.h.call(method, f"/api/client/servers/{self.ident}{path}", body, key=key or self.client)

    def row(self):
        return mariadb(f"SELECT e.name, s.image, s.startup, s.status FROM servers s JOIN eggs e ON e.id = s.egg_id WHERE s.id = {self.id};", DB).rstrip("\n").split("\t")

    def state(self):
        return self.api("GET", "/resources")[1]["attributes"]["current_state"]

    def install(self, software):
        """Its newest version, as the page would do it."""
        st, versions = self.api("GET", f"/extensions/versions/{software}")
        versions = (versions or {}).get("data") if st == 200 else check(f"{software}: versions", False, (st, versions)) and None
        if not versions:
            return None, None
        version = next(v["id"] for v in versions if v["stable"])
        st, d = self.api("GET", f"/extensions/versions/{software}/{version}")
        check(f"{software}: {len(versions)} versions, the newest is {version}", st == 200, (st, d))
        st, job = self.api("POST", "/extensions/versions", {"software": software, "version": version})
        if st == 200:
            job = wait_until(lambda: (lambda j: j if j["status"] != "running" else None)(self.api("GET", "/extensions/job")[1]["job"]), 240, 1)
        return (st, job), d

    def runs(self, software, label):
        st, body = self.api("POST", "/power", {"signal": "start"})
        up = wait_until(lambda: self.state() == "running", 150, 1)
        answer = wait_until(lambda: ping(os.path.basename(self.volume), self.alloc["port"]), 20, 1)
        log = self.api("GET", "/resources")[1] if up else run(["docker", "logs", "--tail", "40", os.path.basename(self.volume)])
        check(f"{label}: starts", up, (st, body, getattr(log, "stdout", log), getattr(log, "stderr", "")))
        named = ((answer or {}).get("version") or {}).get("name", "")
        check(f"{label}: answers players on its own port, as {named!r}", answer and NAMES[software].lower() in json.dumps(answer).lower(), (answer, run(["docker", "port", os.path.basename(self.volume)]).stdout))
        return up

    def stops(self, label):
        t = time.time()
        self.api("POST", "/power", {"signal": "stop"})
        check(f"{label}: stops", wait_until(lambda: self.state() == "offline", 40, 0.5), self.state())
        check(f"{label}: stops by its own command, not killed", time.time() - t < 29, time.time() - t)

    def switch(self, software, first):
        label = f"to {NAMES[software]}" + ("" if first else " again")
        before = self.row()
        done, d = self.install(software)
        ok = done and done[0] == 200 and done[1] and done[1]["status"] == "done"
        check(f"{label}: installed", ok, done)
        s = (d or {}).get("switch") or {}
        now = self.row()
        check(f"{label}: the page said what changes, and it did", s and [s["egg"]["to"], s["image"]["to"], s["startup"]["to"]] == now[:3] and [s["egg"]["from"], s["image"]["from"], s["startup"]["from"]] == before[:3], (s, before, now))
        st, page = self.api("GET", "/extensions/versions")
        check(f"{label}: the page knows what runs", page["current"]["id"] == software and page["current"]["version"], page["current"])
        if self.runs(software, label):
            self.stops(label)

    def read(self, name):
        try:
            return open(f"{self.volume}/{name}").read()
        except OSError:
            return ""

    def edit(self, name, old, new):
        text = self.read(name)
        check(f"{name} is there to edit", old in text, text[:300])
        with open(f"{self.volume}/{name}", "w") as f:
            f.write(text.replace(old, new))


def proxies(h, app, client, node):
    st, body = h.call("PATCH", "/api/application/extensions/versions", {"enabled": True}, key=app)
    check("the version changer is on", st == 200, (st, body))
    p = Proxy(h, app, client, node)
    st, page = p.api("GET", "/extensions/versions")
    check("a proxy can pick Velocity, BungeeCord and Lilac", [s["id"] for s in page["software"]] == list(NAMES) and not any(s.get("locked") for s in page["software"]), page)
    done, d = p.install("velocity")
    check("Velocity on its own egg: only the jar changes", done and done[1]["status"] == "done" and "switch" not in d and p.row()[0] == "Velocity", (done, d))

    # Somebody who owns the server but doesn't run the panel.
    st, user = h.call("POST", "/api/application/users", {"email": "o@e2e.local", "username": "owner", "first_name": "O", "last_name": "W", "password": fs.ADMIN_PW}, key=app)
    owner = user["attributes"]["id"]
    mariadb(f"UPDATE servers SET owner_id = {owner} WHERE id = {p.id};", DB)
    o = fs.Http()
    o.call("GET", "/sanctum/csrf-cookie", session=True)
    o.call("POST", "/auth/login", {"user": "owner", "password": fs.ADMIN_PW}, session=True)
    st, key = o.call("POST", "/api/client/account/api-keys", {"description": "o", "allowed_ips": []}, session=True)
    key = key["attributes"]["identifier"] + key["meta"]["secret_token"]
    st, page = p.api("GET", "/extensions/versions", key=key)
    check("an owner who isn't an admin: the other proxies are locked", [s["id"] for s in page["software"] if s.get("locked")] == ["bungeecord", "lilac"], page)
    version = p.api("GET", "/extensions/versions/bungeecord")[1]["data"][0]["id"]
    st, body = p.api("POST", "/extensions/versions", {"software": "bungeecord", "version": version}, key=key)
    check("an owner who isn't an admin: can't switch", st == 403 and "administrator" in json.dumps(body), (st, body))

    # A panel without the Lilac egg gets it from the library.
    mariadb("DELETE FROM egg_variables WHERE egg_id IN (SELECT id FROM eggs WHERE name = 'Lilac'); DELETE FROM eggs WHERE name = 'Lilac';", DB)
    p.switch("bungeecord", True)
    p.edit("config.yml", "motd: '&1Another Bungee server'", "motd: 'kept by the switch'")
    d = p.api("GET", "/extensions/versions/lilac/" + p.api("GET", "/extensions/versions/lilac")[1]["data"][0]["id"])[1]
    check("Lilac: the page says that the egg gets added", d["switch"]["adds_egg"], d)
    p.switch("lilac", True)
    p.switch("velocity", True)
    p.edit("velocity.toml", "A Velocity Server", "kept too")

    p.switch("bungeecord", False)
    check("BungeeCord has its old settings", "kept by the switch" in p.read("config.yml"), p.read("config.yml")[:300])
    p.switch("velocity", False)
    check("Velocity has its old settings", "kept too" in p.read("velocity.toml"), p.read("velocity.toml")[:300])

    if p.runs("velocity", "before a switch while it runs"):
        st, body = p.api("POST", "/extensions/versions", {"software": "bungeecord", "version": version})
        check("a running server: says to stop it first", st == 409 and "Stop the server" in json.dumps(body), (st, body))
        check("a running server: nothing changed", p.row()[0] == "Velocity" and p.state() == "running", p.row())
        p.stops("at the end")


def main():
    try:
        fs.install_panel()
        h = fs.Http()
        app, client = fs.login(h)
        nodes = fs.create_nodes(h, app)
        fs.start_daemon(h, app, 1, nodes[0])
        proxies(h, app, client, nodes[0])
    except Exception as e:
        import traceback
        traceback.print_exc()
        check("run finished without an exception", False, repr(e))
    finally:
        fs.stop_all()
        fs.remove_leftover_containers()
    failed = [r for r in fs.RESULTS if not r[1]]
    print(f"\n{len(fs.RESULTS) - len(failed)}/{len(fs.RESULTS)} passed" + "".join(f"\nFAIL {n}  {d}" for n, _, d in failed))
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
