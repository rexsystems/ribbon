#!/usr/bin/env python3
"""Runs the installer's wizard on a throwaway machine, typing the answers in a
real terminal, then checks that what it set up works.

    python3 tests/installer/wizard.py SCENARIO --binaries DIR

Scenarios: lan, domain, tunnel-dashboard, tunnel-login, repeat (lan twice), and
split: the panel alone, then a node that connects to it, and migrate: a machine
that looks like Pterodactyl with Wings, first with a panel that can't start, and
databases: `ribbon database-host:setup` on a machine installed without one.
Needs root, systemd and Docker's kernel features. It installs packages and
changes the system: only for CI and disposable containers or VMs.

Cloudflare and Let's Encrypt are simulated: a local HTTPS server takes the place
of Cloudflare's edge, and small scripts the place of cloudflared and certbot.
"""
import argparse
import http.client
import http.cookiejar
import json
import os
import pty
import re
import select
import signal
import ssl
import subprocess
import sys
import textwrap
import time
import urllib.parse
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
INSTALLER = os.path.join(HERE, "..", "..", "installer", "install.sh")
WORK = "/tmp/ribbon-wizard-test"
PANEL, NODE = "panel.ribbon.test", "node.ribbon.test"
PASSWORD = "wizard-test-password"
TOKEN_JSON = '{"a":"0123456789abcdef0123456789abcdef","t":"11111111-2222-3333-4444-555555555555","s":"c2VjcmV0c2VjcmV0c2VjcmV0"}'


def sh(cmd, check=True):
    r = subprocess.run(cmd, shell=True, text=True, capture_output=True)
    if check and r.returncode:
        raise SystemExit(f"FAILED: {cmd}\n{r.stdout}{r.stderr}")
    return r.stdout.strip()


def step(msg):
    print(f"\n### {msg}", flush=True)


def write(path, text, mode=0o755):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(textwrap.dedent(text).lstrip("\n"))
    os.chmod(path, mode)


# ---------- the simulated internet ----------
def make_ca():
    sh(f"""cd {WORK}
    openssl req -x509 -newkey rsa:2048 -nodes -days 30 -keyout ca.key -out ca.crt -subj '/CN=Ribbon test CA' \
      -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign
    openssl req -newkey rsa:2048 -nodes -keyout edge.key -out edge.csr -subj /CN={PANEL}
    printf 'subjectAltName=DNS:{PANEL},DNS:{NODE}\nbasicConstraints=CA:FALSE\n' > san
    openssl x509 -req -in edge.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 30 -extfile san -out edge.crt""")
    if os.path.isdir("/usr/local/share/ca-certificates"):
        sh(f"cp {WORK}/ca.crt /usr/local/share/ca-certificates/ribbon-test.crt && update-ca-certificates")
    else:
        sh(f"cp {WORK}/ca.crt /etc/pki/ca-trust/source/anchors/ribbon-test.crt && update-ca-trust")
    with open("/etc/hosts", "a") as f:
        f.write(f"127.0.0.1 {PANEL} {NODE}\n")


EDGE = """
    import http.server, http.client, os, ssl, sys
    ROUTES = {"%s": 8100, "%s": 8080}
    class H(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        def go(self):
            # Like Cloudflare: no tunnel, no answer from the origin.
            if not os.path.exists("%s/tunnel-up"):
                return self.reply(530, [], b"error code: 1033")
            body = self.rfile.read(int(self.headers.get("content-length") or 0))
            c = http.client.HTTPConnection("127.0.0.1", ROUTES[self.headers["host"].split(":")[0]], timeout=30)
            try:
                c.request(self.command, self.path, body, {**dict(self.headers), "x-forwarded-proto": "https"})
                r = c.getresponse()
                self.reply(r.status, r.getheaders(), r.read())
            except OSError:
                self.reply(502, [], b"error code: 502")
        def reply(self, code, headers, body):
            self.send_response(code)
            for k, v in headers:
                if k.lower() not in ("transfer-encoding", "connection", "content-length"): self.send_header(k, v)
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            if self.command != "HEAD": self.wfile.write(body)
        do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = do_HEAD = go
        def log_message(self, *a): pass
    s = http.server.ThreadingHTTPServer(("127.0.0.1", 443), H)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain("%s/edge.crt", "%s/edge.key")
    s.socket = ctx.wrap_socket(s.socket, server_side=True)
    s.serve_forever()
""" % (PANEL, NODE, WORK, WORK, WORK)

CLOUDFLARED = f"""
    #!/bin/bash
    # Stands in for cloudflared: same commands and files, no Cloudflare.
    echo "$*" >>{WORK}/cloudflared.log
    unit() {{ printf '[Service]\\nExecStart=/bin/sh -c "touch {WORK}/tunnel-up; exec sleep infinity"\\n[Install]\\nWantedBy=multi-user.target\\n' >/etc/systemd/system/cloudflared.service; systemctl daemon-reload; systemctl enable --now cloudflared; }}
    case "$*" in
      --version) echo "cloudflared version 0.0.0 (test)" ;;
      "service install eyJ"*) [ -e {WORK}/token-tried ] && unit || {{ touch {WORK}/token-tried; exit 1; }} ;;
      "service uninstall") ;;
      "--config /etc/cloudflared/config.yml service install") grep -q '^tunnel: 1111' /etc/cloudflared/config.yml && unit ;;
      "tunnel login") echo "Please open the following URL: https://dash.cloudflare.com/argotunnel?x"; sleep 1; mkdir -p ~/.cloudflared; echo cert >~/.cloudflared/cert.pem ;;
      "tunnel create --credentials-file "*) printf '%s' '{{"AccountTag":"a","TunnelSecret":"s","TunnelID":"11111111-2222-3333-4444-555555555555"}}' >"$4" ;;
      "tunnel route dns --overwrite-dns "*) echo "INF Added CNAME $6 which will route to this tunnel" ;;
      "tunnel route dns "*"{NODE}") echo "ERR An A, AAAA, or CNAME record with that host already exists." >&2; exit 1 ;;
      "tunnel route dns "*) echo "INF Added CNAME $5 which will route to this tunnel" ;;
      *) echo "unexpected: $*" >&2; exit 1 ;;
    esac
"""

CERTBOT = f"""
    #!/bin/bash
    # Stands in for certbot: hands out the test CA's certificate, the first time not.
    echo "$*" >>{WORK}/certbot.log
    [ "$1" = plugins ] && {{ echo "* nginx"; exit 0; }}
    if [ ! -e {WORK}/certbot-tried ]; then touch {WORK}/certbot-tried; echo "  Detail: DNS problem: NXDOMAIN looking up A for {PANEL}"; exit 1; fi
    while [ $# -gt 0 ]; do [ "$1" = -d ] && d="$2"; shift; done
    mkdir -p "/etc/letsencrypt/live/$d"
    cp {WORK}/edge.crt "/etc/letsencrypt/live/$d/fullchain.pem"; cp {WORK}/edge.key "/etc/letsencrypt/live/$d/privkey.pem"
    for f in /etc/nginx/sites-available/ribbon.conf /etc/nginx/conf.d/ribbon.conf; do
      [ -f "$f" ] && sed -i "s|listen 80;|listen 80; listen 443 ssl; ssl_certificate /etc/letsencrypt/live/$d/fullchain.pem; ssl_certificate_key /etc/letsencrypt/live/$d/privkey.pem;|" "$f"
    done
    systemctl reload nginx
"""


# ---------- typing ----------
def run_wizard(args, answers, timeout=1500, command=None):
    """`curl ... | bash` in a terminal: the script on stdin, answers on /dev/tty.
    answers: (what the screen says, what to type), in order."""
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm"
        os.execvp("bash", ["bash", "-c", command or f"cat '{INSTALLER}' | bash -s -- {args}"])
    seen, todo, end = "", list(answers), time.time() + timeout
    while True:
        if time.time() > end:
            os.kill(pid, signal.SIGKILL)
            raise SystemExit(f"\nTIMED OUT waiting for {todo[0][0] if todo else 'the end'}")
        if fd in select.select([fd], [], [], 1)[0]:
            try:
                data = os.read(fd, 65536).decode("utf-8", "replace")
            except OSError:
                break
            if not data:
                break
            sys.stdout.write(data)
            sys.stdout.flush()
            seen += re.sub(r"\x1b\[[0-9;]*m", "", data)
        # Only once the prompt is there: "Choice [1]: ", "Question: ", "Press Enter ...".
        if todo and (m := re.search(todo[0][0] + r"[^\n]*(?:(?:\n(?!  \?)[^\n]*)*\n  \? Choice \[1\]: |: |and I'll check )$", seen.replace("\r", ""))):
            seen = seen.replace("\r", "")[m.end():]
            os.write(fd, (todo.pop(0)[1] + "\n").encode())
    code = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
    if todo:
        raise SystemExit(f"\nNEVER ASKED: {todo[0][0]} (exit {code})")
    if code:
        raise SystemExit(f"\nINSTALLER FAILED: exit {code}")


# ---------- checks ----------
def check(what, ok, detail=""):
    print(f"  {'ok  ' if ok else 'FAIL'} {what} {detail if not ok else ''}", flush=True)
    if not ok:
        print(sh("journalctl -u ribbon -u ribbon-wings -u mariadb -n 60 --no-pager", check=False))
        raise SystemExit(1)


class Panel:
    def __init__(self, url):
        self.url, self.jar = url, http.cookiejar.CookieJar()
        ctx = ssl.create_default_context(cafile=f"{WORK}/ca.crt") if os.path.exists(f"{WORK}/ca.crt") else None
        h = [urllib.request.HTTPCookieProcessor(self.jar)] + ([urllib.request.HTTPSHandler(context=ctx)] if ctx else [])
        self.o = urllib.request.build_opener(*h)

    def call(self, method, path, body=None):
        xsrf = next((c.value for c in self.jar if c.name == "XSRF-TOKEN"), "")
        req = urllib.request.Request(self.url + path, method=method, data=json.dumps(body).encode() if body is not None else None,
                                     headers={"Accept": "application/json", "Content-Type": "application/json", "X-XSRF-TOKEN": urllib.parse.unquote(xsrf), "Referer": self.url})
        try:
            with self.o.open(req, timeout=40) as r:
                text = r.read()
                return r.status, json.loads(text) if text else None
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode("utf-8", "replace")[:500]


def verify(url, node, nodes=1):
    step(f"Checking {url}")
    p = Panel(url)
    p.call("GET", "/sanctum/csrf-cookie")
    code, body = p.call("POST", "/auth/login", {"user": "boss", "password": PASSWORD})
    check("admin can sign in", code == 200 and body["data"]["complete"], f"{code} {body}")
    code, body = p.call("GET", "/api/application/nodes?include=allocations")
    check("the panel has the node", code == 200 and len(body["data"]) == nodes, f"{code} {body}")
    n = body["data"][0]["attributes"]
    check("its address", {k: n[k] for k in node} == node, str(n))
    ports = sorted(a["attributes"]["port"] for a in n["relationships"]["allocations"]["data"])
    check("its game ports", ports == [25565, 25566, 25567, 27015], str(ports))
    code, body = p.call("GET", f"/api/application/nodes/{n['id']}/system")
    check("the panel reaches the node", code == 200 and body["online"], f"{code} {body}")
    code, body = p.call("GET", "/api/application/database-hosts")
    check("one database host", code == 200 and len(body["data"]) == 1, f"{code} {body}")
    h = body["data"][0]["attributes"]
    code, body = p.call("PATCH", f"/api/application/database-hosts/{h['id']}", {"name": h["name"], "host": h["host"], "port": h["port"], "username": h["username"]})
    check("the panel can use it", code == 200, f"{code} {body}")

    cli = "mariadb" if sh("command -v mariadb", check=False) else "mysql"
    sh(f"""{cli} -uroot -e "CREATE USER IF NOT EXISTS probe@'%' IDENTIFIED BY 'probe'" """)
    probe = f"timeout 5 bash -c 'exec 3<>/dev/tcp/{{}}/3306 && head -c 1 <&3' >/dev/null 2>&1"
    sh("docker image inspect debian:13-slim >/dev/null 2>&1 || docker pull -q debian:13-slim")
    sh(f"docker run --rm --network ribbon_nw debian:13-slim {probe.format(h['host'])}")
    check("a game server's container reaches MariaDB", True)
    # Another machine: a network namespace on a cable of its own.
    sh("ip link del rbtest0", check=False)
    other = subprocess.Popen(["unshare", "-n", "sleep", "300"])
    time.sleep(1)
    inside = f"nsenter -t {other.pid} -n "
    sh(f"ip link add rbtest0 type veth peer name rbtest1 && ip link set rbtest1 netns {other.pid} && ip addr add 10.99.0.1/24 dev rbtest0 && ip link set rbtest0 up"
       f" && {inside}ip addr add 10.99.0.2/24 dev rbtest1 && {inside}ip link set rbtest1 up")
    time.sleep(1)
    check("another machine reaches SFTP", subprocess.run(inside + probe.format("10.99.0.1").replace("/3306", "/2022"), shell=True).returncode == 0)
    check("but not MariaDB", subprocess.run(inside + probe.format("10.99.0.1"), shell=True).returncode != 0)
    other.kill()
    for unit in ("ribbon", "ribbon-wings", "docker"):
        check(f"{unit} starts on boot", sh(f"systemctl is-enabled {unit}", check=False) == "enabled")


COMMON = [("Admin username", "boss"), ("Admin password", PASSWORD), ("Ports for game servers", "25565-25567, 27015")]
END = [("Let users create MySQL", "1"), ("Who may connect", "1"), ("Start\\?", "1")]


PTERODACTYL_NGINX = """
    server {
        listen 80;
        server_name _;
        root /var/www/pterodactyl/public;
        index index.html index.htm index.php;
        charset utf-8;

        location / {
            try_files $uri $uri/ /index.php?$query_string;
        }

        location ~ \\.php$ {
            fastcgi_split_path_info ^(.+\\.php)(/.+)$;
            fastcgi_pass unix:/run/php/php8.3-fpm.sock;
        }

        location ~ /\\.ht {
            deny all;
        }
    }
"""
CRON = "* * * * * php /var/www/pterodactyl/artisan schedule:run >> /dev/null 2>&1"


def web_user():
    """Who the website runs as: some put Pterodactyl's cron job there."""
    return "www-data" if sh("id www-data", check=False) else "nginx"


def become_pterodactyl():
    """Turns a fresh Ribbon machine into what Pterodactyl's guide leaves behind:
    the same database and node, with its own .env, nginx site, worker and cron."""
    env = open("/etc/ribbon/.env").read()
    keep = [l for l in env.splitlines() if re.match(r"(APP_KEY|APP_URL|APP_NAME|DB_\w+)=", l)]
    # With a database user of its own, as in the guide.
    cli = "mariadb" if sh("command -v mariadb", check=False) else "mysql"
    sh(f"""{cli} -uroot -e "CREATE USER pterodactyl@127.0.0.1 IDENTIFIED BY 'from-the-guide'; GRANT ALL ON panel.* TO pterodactyl@127.0.0.1 WITH GRANT OPTION" """)
    keep = [l for l in keep if not re.match("DB_(USERNAME|PASSWORD)=", l)] + ["DB_USERNAME=pterodactyl", "DB_PASSWORD=from-the-guide"]
    sh("systemctl disable --now ribbon ribbon-wings ribbon-update.path; rm -rf /etc/ribbon /etc/systemd/system/ribbon*; systemctl daemon-reload", check=False)
    write("/var/www/pterodactyl/.env", "\n".join(keep) + "\n", 0o600)
    cfg = next(p for p in ("/etc/ribbon-wings/config.yml", "/etc/pterodactyl/config.yml") if os.path.exists(p))
    text = open(cfg).read()
    os.makedirs("/etc/pterodactyl", exist_ok=True)
    os.rename(cfg, "/etc/pterodactyl/config.yml")
    # A certificate from Let's Encrypt, about to end.
    live = f"/etc/letsencrypt/live/{NODE}"
    os.makedirs(live, exist_ok=True)
    sh(f"openssl req -x509 -newkey rsa:2048 -nodes -days 3 -subj /CN={NODE} -keyout {live}/privkey.pem -out {live}/fullchain.pem")
    text, n = re.subn(r"(?m)^(  ssl:\n)(?:    .*\n)+", rf"\1    enabled: true\n    cert: {live}/fullchain.pem\n    key: {live}/privkey.pem\n", text)
    check("the node's config has an ssl section", n == 1, text)
    # Pterodactyl is reached through nginx, not on Ribbon's own port.
    text, n = re.subn(r"(?m)^(remote: .*):8100", r"\1", text)
    check("the node's config has the panel's address", n == 1, text)
    write("/etc/pterodactyl/config.yml", text, 0o600)
    for name in ("wings", "pteroq"):
        write(f"/etc/systemd/system/{name}.service", "[Service]\nExecStart=/bin/sleep infinity\n[Install]\nWantedBy=multi-user.target\n", 0o644)
    write("/usr/local/bin/wings", "#!/bin/sh\n")
    sh("systemctl daemon-reload && systemctl enable --now wings pteroq")
    sh("apt-get install -y -qq nginx cron >/dev/null 2>&1 || dnf install -y -q nginx cronie")
    write("/etc/nginx/conf.d/pterodactyl.conf", PTERODACTYL_NGINX, 0o644)
    sh("rm -f /etc/nginx/sites-enabled/default; systemctl restart nginx")
    write("/etc/cron.d/pterodactyl", CRON.replace("* php", "* root php") + "\n", 0o644)
    sh(f"echo '{CRON}' | crontab -u root -")
    sh(f"(echo '# mine'; echo '5 4 * * * echo mine'; echo '{CRON}') | crontab -u {web_user()} -")


def crons_on():
    """How many places still run Pterodactyl's schedule."""
    lines = sh(f"crontab -l; crontab -u {web_user()} -l; cat /etc/cron.d/pterodactyl").splitlines()
    return sum("schedule:run" in l and not l.startswith("#") for l in lines)


def install(binaries, *args):
    r = subprocess.run(["bash", INSTALLER, *args, "--yes", "--binaries", binaries], text=True, capture_output=True, stdin=subprocess.DEVNULL)
    print(r.stdout + r.stderr, flush=True)
    return r.returncode, r.stdout + r.stderr


def signs_in(url):
    # A reloaded nginx or a restarting panel needs a moment.
    for _ in range(20):
        p = Panel(url)
        try:
            p.call("GET", "/sanctum/csrf-cookie")
            if p.call("POST", "/auth/login", {"user": "boss", "password": PASSWORD})[0] == 200:
                return True
        except OSError:
            pass
        time.sleep(1)
    return False


def mysql(query):
    cli = "mariadb" if sh("command -v mariadb", check=False) else "mysql"
    return sh(f"""{cli} -uroot -N -B -e "{query}" """)


def accounts():
    return mysql("SELECT CONCAT(user, '@', host) FROM mysql.user WHERE user LIKE 'ribbon%host%'").split()


def databases(args, binaries, both):
    """A panel and node without databases, where `ribbon database-host:setup` comes later."""
    run_wizard(args, [both, ("How will people open", "3"), ("address on your network", ""), ("Your email", "boss@example.com"), *COMMON, ("Let users create MySQL", "2"), END[2]])
    ip = sh("ip -4 route get 1.1.1.1 | sed -n 's/.* src \\([0-9.]*\\).*/\\1/p'")
    url, node = f"http://{ip}:8100", {"fqdn": ip, "scheme": "http", "behind_proxy": False, "daemon_listen": 8080}
    for _ in range(60):
        gateway = sh("docker network inspect ribbon_nw -f '{{ (index .IPAM.Config 0).Gateway }}'", check=False)
        if gateway:
            break
        time.sleep(1)
    p = Panel(url)
    p.call("GET", "/sanctum/csrf-cookie")
    p.call("POST", "/auth/login", {"user": "boss", "password": PASSWORD})

    def hosts():
        return [h["attributes"] for h in p.call("GET", "/api/application/database-hosts")[1]["data"]]

    def ribbon(*cmd, env=None):
        r = subprocess.run(["ribbon", *cmd], text=True, capture_output=True, stdin=subprocess.DEVNULL, env={**os.environ, **(env or {})})
        print(r.stdout + r.stderr, flush=True)
        return r.returncode, r.stdout + r.stderr

    def untouched():
        pid = sh("pidof mariadbd mysqld", check=False)
        return (mysql("SELECT @@global.bind_address"), "ribbon_mariadb" in sh("nft list ruleset 2>/dev/null", check=False), os.path.exists("/etc/ribbon/mariadb.nft"),
                sh("systemctl is-enabled ribbon-mariadb-firewall", check=False) == "enabled" or os.path.exists("/etc/systemd/system/ribbon-mariadb-firewall-check.timer"), accounts(), len(hosts()), bool(pid))

    before = untouched()
    check("no database host yet, MariaDB is local", before[1:] == (False, False, False, [], 0, True) and before[0].startswith("127."), str(before))

    step("By hand, with an account that doesn't exist")
    code, out = ribbon("database-host:make", "--name", "x", "--host", "0.0.0.0", "--username", "nobody", "--password", "x")
    check("0.0.0.0 is refused", code != 0 and "database-host:setup" in out and "listen everywhere" in out)
    code, out = ribbon("database-host:make", "--name", "x", "--host", "127.0.0.1", "--username", "nobody", "--password", "x")
    check("a refused account is explained", code != 0 and "turned down nobody" in out and "database-host:setup" in out)

    step("MariaDB can't start with the new address: everything goes back")
    squatter = subprocess.Popen([sys.executable, "-c", f"import socket,time; s=socket.socket(); s.bind(('{gateway}',3306)); s.listen(); time.sleep(600)"])
    time.sleep(1)
    code, out = ribbon("database-host:setup")
    squatter.kill()
    squatter.wait()
    check("it says so", code != 0 and "Everything is back as it was" in out)
    check("nothing is left", untouched() == before, str(untouched()))

    step("The panel can't use it: everything goes back")
    r = subprocess.run(["bash", INSTALLER, "--database-host"], text=True, capture_output=True, stdin=subprocess.DEVNULL, env={**os.environ, "RIBBON_SETUP_BIN": "/bin/false", "RIBBON_SETUP_NODE": "x"})
    print(r.stdout + r.stderr, flush=True)
    check("it says so", r.returncode != 0 and "Everything is back as it was" in r.stderr)
    check("nothing is left", untouched() == before, str(untouched()))

    step("MariaDB that others already use from outside, with an account of the same name")
    folder = next(d for d in ("/etc/mysql/mariadb.conf.d", "/etc/mysql/mysql.conf.d", "/etc/my.cnf.d") if os.path.isdir(d))
    write(f"{folder}/zzz-mine.cnf", "[mysqld]\nbind-address = 0.0.0.0\n", 0o644)
    sh("systemctl reset-failed; systemctl restart mariadb || systemctl restart mysql")
    mysql("CREATE USER ribbon_host@'%' IDENTIFIED BY 'Mine-12345'")
    code, out = ribbon("database-host:setup")
    made = [a for a in accounts() if a != "ribbon_host@%"]
    check("it adds a database host", code == 0 and len(hosts()) == 1 and hosts()[0]["host"] == gateway, out)
    check("with its own account, only for this machine", len(made) == 1 and made[0].startswith("ribbon_host_") and "%" not in made[0], str(accounts()))
    check("and leaves the firewall alone", not untouched()[1])
    sh(f"""$(command -v mariadb || command -v mysql) --no-defaults -h {gateway} -uribbon_host -pMine-12345 -e 'SELECT 1'""")
    code, out = ribbon("database-host:setup", "--access", "local")
    check("asked for, it closes the port", code == 0 and "closed to the internet" in out and untouched()[1] and len(hosts()) == 1)
    check("and still leaves the other account", "ribbon_host@%" in accounts() and len({a.split("@")[0] for a in accounts()}) == 2, str(accounts()))
    sh("systemctl disable --now ribbon-mariadb-firewall ribbon-mariadb-firewall-check.timer; rm -f /etc/systemd/system/ribbon-mariadb-firewall* /etc/systemd/system/nftables.service.d/ribbon-mariadb.conf /etc/ribbon/mariadb.nft; systemctl daemon-reload")
    code, body = p.call("DELETE", f"/api/application/database-hosts/{hosts()[0]['id']}")
    check("removed again", code == 204, f"{code} {body}")
    for a in accounts():
        mysql("DROP USER '%s'@'%s'" % tuple(a.split("@")))
    os.remove(f"{folder}/zzz-mine.cnf")
    sh("systemctl reset-failed; systemctl restart mariadb || systemctl restart mysql")
    check("as at the start", untouched() == before, str(untouched()))

    step("Now for real")
    code, out = ribbon("database-host:setup")
    check("it finishes", code == 0 and "MariaDB is ready for game servers" in out)
    verify(url, node)

    step("Again: nothing to do")
    pid = sh("pidof mariadbd mysqld", check=False)
    code, out = ribbon("database-host:setup")
    check("it says so and leaves MariaDB alone", code == 0 and "Nothing was changed" in out and pid == sh("pidof mariadbd mysqld", check=False))

    step("Something else removes the firewall table: the port is closed again")
    table = lambda: "ribbon_mariadb" in sh("nft list tables", check=False)
    sh("nft delete table inet ribbon_mariadb")
    check("the table is gone", not table())
    end = time.time() + 50
    while not table() and time.time() < end:
        time.sleep(1)
    check("and comes back by itself", table())
    conf = next((p for p in ("/etc/nftables.conf", "/etc/sysconfig/nftables.conf") if os.path.exists(p)), None)
    if conf and os.path.exists("/.dockerenv"):
        was = open(conf).read()
        write(conf, "flush ruleset\ntable inet filter { }\n")
        sh("systemctl stop ribbon-mariadb-firewall-check.timer")
        for how in ("restart", "reload"):
            sh(f"systemctl {how} nftables")
            check(f"a {how} of nftables keeps it", "inet filter" in sh("nft list tables") and table())
        write(conf, was)
        sh("systemctl start ribbon-mariadb-firewall-check.timer; systemctl restart docker ribbon-wings")
        time.sleep(15)

    step("A database host from before that: running it again is enough")
    sh("systemctl disable --now ribbon-mariadb-firewall-check.timer; rm -f /etc/systemd/system/ribbon-mariadb-firewall-check.* /etc/systemd/system/nftables.service.d/ribbon-mariadb.conf; systemctl daemon-reload")
    code, out = ribbon("database-host:setup")
    check("it finishes", code == 0 and "comes back by itself" in out)
    check("the timer runs", sh("systemctl is-active ribbon-mariadb-firewall-check.timer", check=False) == "active")
    verify(url, node)

    step("The account's password was changed: it's repaired")
    for a in accounts():
        mysql("ALTER USER '%s'@'%s' IDENTIFIED BY 'Something-3lse'" % tuple(a.split("@")))
    code, out = ribbon("database-host:setup")
    check("it finishes", code == 0)
    verify(url, node)

    step("The same through install.sh")
    code, out = install(binaries, "--database-host")
    check("it finds the panel here", code == 0 and "Nothing was changed" in out)

    # Two other machines, on a network of their own.
    sh("ip link del rbtest0; ip link add rbbridge type bridge; ip addr add 10.98.0.1/24 dev rbbridge; ip link set rbbridge up", check=False)
    outside = {}
    for n in (2, 3):
        m = outside[n] = subprocess.Popen(["unshare", "-n", "sleep", "900"])
        time.sleep(1)
        inside = f"nsenter -t {m.pid} -n "
        sh(f"ip link add rbo{n} type veth peer name rbi{n} && ip link set rbi{n} netns {m.pid} && ip link set rbo{n} master rbbridge up"
           f" && {inside}ip addr add 10.98.0.{n}/24 dev rbi{n} && {inside}ip link set rbi{n} up && {inside}ip route add default via 10.98.0.1")
    time.sleep(1)
    cli = "mariadb" if sh("command -v mariadb", check=False) else "mysql"

    def reaches(n):
        """Whether that machine gets an answer from MariaDB at the address the panel shows."""
        return subprocess.run(f"nsenter -t {outside[n].pid} -n timeout 5 bash -c 'exec 3<>/dev/tcp/{hosts()[0]['host']}/3306 && head -c 1 <&3' >/dev/null 2>&1", shell=True).returncode == 0

    def works(what, host, who):
        h = hosts()
        check(f"{what}: still one database host, at the right address", len(h) == 1 and h[0]["host"] == host, str(h))
        code, body = p.call("PATCH", f"/api/application/database-hosts/{h[0]['id']}", {k: h[0][k] for k in ("name", "host", "port", "username")})
        check(f"{what}: the panel can use it", code == 200, f"{code} {body}")
        sh(f"docker run --rm --network ribbon_nw debian:13-slim timeout 5 bash -c 'exec 3<>/dev/tcp/{host}/3306 && head -c 1 <&3' >/dev/null")
        check(f"{what}: so can a game server", True)
        check(f"{what}: who gets in from outside", (reaches(2), reaches(3)) == who, str((reaches(2), reaches(3))) + sh("nft list table inet ribbon_mariadb", check=False))
        check(f"{what}: only the account the panel uses is left", {a.split("@")[0] for a in accounts()} == {h[0]["username"]}, str(accounts()))
        if host != gateway:
            check(f"{what}: which can't sign in from outside", not any("%" in a for a in accounts()), str(accounts()))

    first = hosts()[0]
    code, out = ribbon("database-host:setup", "--access", "1.2.3")
    check("a wrong address changes nothing", code != 0 and "isn't an IPv4 address" in out and hosts()[0] == first)

    ufw = os.path.exists("/.dockerenv") and bool(sh("command -v apt-get", check=False))
    if ufw:
        step("From here on with ufw, which turns everything else away")
        sh("DEBIAN_FRONTEND=noninteractive apt-get install -y -qq ufw >/dev/null 2>&1; ufw allow 8100/tcp; ufw allow 8080/tcp; ufw --force enable")
        check("ufw is on", "Status: active" in sh("ufw status"))

    step("Certain addresses")
    code, out = ribbon("database-host:setup", "--access", "10.98.0.2, 192.0.2.0/24")
    check("it finishes", code == 0 and "open only to 10.98.0.2, 192.0.2.0/24" in out)
    works("addresses", ip, (True, False))
    check("the same database host, not a new one", hosts()[0]["id"] == first["id"])

    step("Public, but an account has no password")
    mysql("CREATE USER open@'%' IDENTIFIED BY ''")
    was = (hosts(), accounts(), open("/etc/ribbon/mariadb.nft").read())
    code, out = ribbon("database-host:setup", "--access", "public")
    check("it's refused", code != 0 and "open@% in MariaDB has no password" in out)
    mysql("DROP USER open@'%'")
    check("and nothing changed", was == (hosts(), accounts(), open("/etc/ribbon/mariadb.nft").read()))

    step("Public, but the panel can't use it: back to the addresses")
    r = subprocess.run(["bash", INSTALLER, "--database-access", "public"], text=True, capture_output=True, stdin=subprocess.DEVNULL,
                       env={**os.environ, "RIBBON_SETUP_BIN": "/bin/false", "RIBBON_SETUP_NODE": "x", "RIBBON_SETUP_WORKING": "1", "RIBBON_SETUP_USER": hosts()[0]["username"]})
    print(r.stdout + r.stderr, flush=True)
    check("it says so", r.returncode != 0 and "Everything is back as it was" in r.stderr)
    check("nothing changed", was == (hosts(), accounts(), open("/etc/ribbon/mariadb.nft").read()))
    works("after the failure", ip, (True, False))

    step("Public, answered in a terminal")
    run_wizard("", [("Who may connect", "3")], command="ribbon database-host:setup")
    works("public", ip, (True, True))
    code, out = ribbon("database-host:setup")
    check("without a terminal it stays public", code == 0 and "Nothing was changed" in out)
    sh("systemctl restart ribbon-mariadb-firewall")
    works("after a restart of the firewall", ip, (True, True))
    before = hosts()
    run_wizard("", [("Who may connect", "")], command="ribbon database-host:setup")
    check("Enter leaves it as it is", hosts() == before)

    step("Back to local, through install.sh in a terminal")
    run_wizard("--database-host", [("Who may connect", "2")])
    works("local", gateway, (False, False))
    if ufw:
        rules = sh("ufw status")
        check("nothing for other machines is left in ufw", not [l for l in rules.splitlines() if "3306" in l and " on " not in l], rules)
        sh("ufw --force disable")
    for m in outside.values():
        m.kill()
    sh("ip link del rbbridge", check=False)
    verify(url, node)


def main():
    a = argparse.ArgumentParser()
    a.add_argument("scenario", choices=["lan", "domain", "tunnel-dashboard", "tunnel-login", "repeat", "split", "migrate", "databases"])
    a.add_argument("--binaries", required=True)
    o = a.parse_args()
    os.makedirs(WORK, exist_ok=True)
    args = f"--binaries '{os.path.abspath(o.binaries)}'"
    both = ("What do you want to install", "1")
    tunnel = {"fqdn": NODE, "scheme": "https", "behind_proxy": True, "daemon_listen": 443}

    if o.scenario in ("lan", "repeat"):
        answers = [both, ("How will people open", "3"), ("address on your network", ""), ("Your email", "not an email"), ("Your email", "boss@example.com"), *COMMON, *END]
        run_wizard(args, answers)
        ip = sh("ip -4 route get 1.1.1.1 | sed -n 's/.* src \\([0-9.]*\\).*/\\1/p'")
        node = {"fqdn": ip, "scheme": "http", "behind_proxy": False, "daemon_listen": 8080}
        verify(f"http://{ip}:8100", node)
        if o.scenario == "repeat":
            step("The same again: nothing may break or be added twice")
            # "Update" comes first now that Ribbon is here.
            run_wizard(args, [(both[0], "2"), *answers[1:]])
            verify(f"http://{ip}:8100", node)
    elif o.scenario == "migrate":
        run_wizard(args, [both, ("How will people open", "3"), ("address on your network", ""), ("Your email", "boss@example.com"), *COMMON, *END])
        become_pterodactyl()
        site = "/etc/nginx/conf.d/pterodactyl.conf"
        original = open(site).read()

        step("Something else has the panel's port: Pterodactyl must stay as it was")
        squatter = subprocess.Popen([sys.executable, "-m", "http.server", "8100", "--bind", "127.0.0.1", "--directory", "/var/empty" if os.path.isdir("/var/empty") else "/mnt"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        code, out = install(o.binaries, "--migrate-panel", "--listen", "127.0.0.1:8100")
        check("it says the panel didn't start", code != 0 and "Pterodactyl stays in charge" in out and "Done." not in out, out)
        check("nginx still serves Pterodactyl", open(site).read() == original)
        check("the queue worker runs", sh("systemctl is-active pteroq", check=False) == "active")
        check("the web user's other cron jobs are untouched", sh(f"crontab -u {web_user()} -l") == f"# mine\n5 4 * * * echo mine\n{CRON}")
        check("all three cron jobs are on", crons_on() == 3 and sh("crontab -l") == CRON and open("/etc/cron.d/pterodactyl").read().startswith("* * * * * root php"), sh("crontab -l; cat /etc/cron.d/pterodactyl"))
        check("Ribbon isn't left running", sh("systemctl is-active ribbon", check=False) != "active")
        squatter.kill()
        squatter.wait()

        step("Now for real")
        code, out = install(o.binaries, "--migrate-panel", "--migrate-node", "--listen", "127.0.0.1:8100")
        check("it finishes", code == 0 and "Done." in out)
        check("nginx sends visitors to Ribbon", "proxy_pass http://127.0.0.1:8100" in open(site).read() and "/api/ribbon" not in original)
        p = Panel("http://127.0.0.1")
        code, body = p.call("GET", "/api/ribbon/config")
        check("the panel answers through nginx", code == 200, f"{code} {body}")
        p.call("GET", "/sanctum/csrf-cookie")
        code, body = p.call("POST", "/auth/login", {"user": "boss", "password": PASSWORD})
        check("the same users", code == 200, f"{code} {body}")
        check("no cron job runs twice", crons_on() == 0 and "\n5 4 * * * echo mine" in sh(f"crontab -u {web_user()} -l"), sh(f"crontab -l; crontab -u {web_user()} -l; cat /etc/cron.d/pterodactyl"))
        check("the old services are off", sh("systemctl is-active pteroq wings", check=False).split() == ["inactive", "inactive"])
        check("it says the node runs, once it does", "ribbon-wings is running" in out and sh("systemctl is-active ribbon-wings", check=False) == "active")
        check("it warns about the certificate", "The node's certificate ends on" in out)
        check("the node loads renewed certificates", os.access("/etc/letsencrypt/renewal-hooks/deploy/ribbon-wings.sh", os.X_OK))

        step("Again, on a machine that already moved")
        sh("ribbon --env /etc/ribbon/.env env:set APP_NAME 'My games'")
        env, nginx = open("/etc/ribbon/.env").read(), open(site).read()
        code, out = install(o.binaries, "--migrate-panel", "--migrate-node")
        check("it finishes", code == 0 and "Done." in out)
        check("Ribbon keeps its own settings", open("/etc/ribbon/.env").read() == env)
        check("the nginx site stays as it was", open(site).read() == nginx)
        check("the backup is still Pterodactyl's", open(site + ".pterodactyl-backup").read() == original)
        check("cron stays off", crons_on() == 0)
        check("both run", sh("systemctl is-active ribbon ribbon-wings", check=False).split() == ["active", "active"])

        step("Again, on another port")
        code, out = install(o.binaries, "--migrate-panel", "--listen", "127.0.0.1:8123")
        check("nginx follows", code == 0 and "proxy_pass http://127.0.0.1:8123;" in open(site).read() and signs_in("http://127.0.0.1"))
        check("the backup is still Pterodactyl's", open(site + ".pterodactyl-backup").read() == original)

        step("Again, while the panel can't start: Pterodactyl must not wake up behind it")
        sh("systemctl stop ribbon")
        squatter = subprocess.Popen([sys.executable, "-m", "http.server", "8123", "--bind", "127.0.0.1", "--directory", "/mnt"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        code, out = install(o.binaries, "--migrate-panel")
        squatter.kill()
        squatter.wait()
        check("it says so", code != 0 and "Pterodactyl stays off" in out)
        check("no cron job and no queue worker", crons_on() == 0 and sh("systemctl is-active pteroq", check=False) != "active")
        check("Ribbon is still the panel", sh("systemctl is-enabled ribbon", check=False) == "enabled")
        check("and comes back by itself", signs_in("http://127.0.0.1"))

        step("The normal install, over the one that moved")
        code, out = install(o.binaries, "--panel", "--local-only", "--domain", PANEL)
        env = open("/etc/ribbon/.env").read()
        check("it finishes", code == 0)
        check("the panel keeps its database, port and name", all(x in env for x in ("DB_USERNAME=pterodactyl", "RIBBON_LISTEN=127.0.0.1:8123", "My games")), env)
        # Its address is https now, so signing in over http ends here: ask the database.
        users = sh("ribbon --env /etc/ribbon/.env check")
        check("and its users, with nobody added", "(1 users)" in users, users)
    elif o.scenario == "split":
        run_wizard(args, [("What do you want to install", "2"), ("How will people open", "3"), ("address on your network", ""), ("Your email", "boss@example.com"), *COMMON[:2], END[2]])
        ip = sh("ip -4 route get 1.1.1.1 | sed -n 's/.* src \\([0-9.]*\\).*/\\1/p'")
        url = f"http://{ip}:8100"
        check("MariaDB only listens on this machine", "127.0.0.1:3306" in sh("ss -ltn"), sh("ss -ltn"))
        check("no node was installed", not os.path.exists("/usr/local/bin/ribbon-wings"))
        p = Panel(url)
        p.call("GET", "/sanctum/csrf-cookie")
        p.call("POST", "/auth/login", {"user": "boss", "password": PASSWORD})
        code, node = p.call("POST", "/api/application/nodes", {"name": "far", "location_id": 1, "fqdn": ip, "scheme": "http", "behind_proxy": False, "memory": 4096, "memory_overallocate": 0,
                                                               "disk": 10000, "disk_overallocate": 0, "daemon_listen": 8080, "daemon_sftp": 2022, "daemon_base": "/var/lib/ribbon-wings/volumes"})
        check("a node made in the panel", code == 201, f"{code} {node}")
        n = node["attributes"]["id"]
        code, body = p.call("POST", f"/api/application/nodes/{n}/allocations", {"ip": ip, "ports": ["25565-25567", "27015"]})
        check("its ports", code == 204, f"{code} {body}")
        code, key = p.call("POST", "/api/application/api-keys", {"memo": "node", "r_nodes": 3})
        check("a key for it", code in (200, 201), f"{code} {key}")
        token = key["meta"]["secret_token"]
        # Update, both, panel, node.
        run_wizard(args, [("What do you want to install", "4"), ("The panel's address", "panel"), ("The panel's address", url), ("The node's number", "99"), ("The token", token),
                          ("The panel's address", ""), ("The node's number", str(n)), ("The token", ""), *END[:2], ("IP address of the panel", ip), END[2]])
        code, body = p.call("GET", f"/api/application/nodes/{n}/system")
        check("the panel reaches the node", code == 200 and body["online"], f"{code} {body}")
        check("MariaDB has its firewall", "ribbon_mariadb" in sh("nft list ruleset"))

        step("Later, --database-host by itself: another account, the first one stays")
        code, out = install(o.binaries, "--database-host", "--panel-ip", ip)
        m = re.search(r"host (\S+), port 3306, user (ribbon_host_\w+), password (\S+)", out)
        check("it prints what to enter in the panel", code == 0 and m, out)
        check("MariaDB has both accounts", sorted(accounts()) == sorted([f"ribbon_host@{ip}", f"{m[2]}@{ip}"]), str(accounts()))
    elif o.scenario == "databases":
        databases(args, o.binaries, both)
    elif o.scenario == "domain":
        make_ca()
        write("/usr/local/bin/certbot", CERTBOT)
        run_wizard(args, [both, ("How will people open", "1"), ("The panel's domain", "1.2.3.4"), ("The panel's domain", f"https://{PANEL}/"), ("What now", "2"),
                          ("Your email", "boss@example.com"), *COMMON, *END, ("What now", "1")])
        verify(f"https://{PANEL}", {"fqdn": PANEL, "scheme": "https", "behind_proxy": False, "daemon_listen": 8080})
        check("the node loads renewed certificates", os.access("/etc/letsencrypt/renewal-hooks/deploy/ribbon-wings.sh", os.X_OK))
    else:
        make_ca()
        write("/usr/local/bin/cloudflared", CLOUDFLARED)
        write(f"{WORK}/edge.py", EDGE)
        subprocess.Popen([sys.executable, f"{WORK}/edge.py"], start_new_session=True)
        import base64
        token = base64.b64encode(TOKEN_JSON.encode()).decode()
        way = "1" if o.scenario == "tunnel-dashboard" else "2"
        ask = [both, ("How will people open", "2"), ("The panel's hostname", PANEL), ("The node's hostname", PANEL), ("The node's hostname", ""),
               ("set up the tunnel", way), ("Your email", "boss@example.com"), *COMMON, *END]
        if way == "1":
            ask += [("Paste it here", "what?"), ("Paste it here", f"sudo cloudflared service install {token}"), ("What now", "1"), ("Paste it here", token), ("Press Enter when you've added them", "")]
        else:
            ask += [("already has a DNS record", "1")]
        # "Press Enter" prompts end without a colon.
        run_wizard(args, ask)
        log = open(f"{WORK}/cloudflared.log").read()
        if way == "1":
            check("the tunnel got only the token", f"service install {token}\n" in log, log)
        else:
            cfg = open("/etc/cloudflared/config.yml").read()
            check("the tunnel's config", f"hostname: {PANEL}\n    service: http://127.0.0.1:8100" in cfg and f"hostname: {NODE}\n    service: http://127.0.0.1:8080" in cfg, cfg)
            check("both DNS records", f"dns 11111111-2222-3333-4444-555555555555 {PANEL}" in log and f"--overwrite-dns 11111111-2222-3333-4444-555555555555 {NODE}" in log, log)
        verify(f"https://{PANEL}", tunnel)
        check("the panel only listens on this machine", "127.0.0.1:8100" in sh("ss -ltn") and "0.0.0.0:8100" not in sh("ss -ltn"))
        check("so does the node", "127.0.0.1:8080" in sh("ss -ltn") and "0.0.0.0:8080" not in sh("ss -ltn"))
    print(f"\n{o.scenario}: everything works")


main()
