#!/usr/bin/env bash
# Ribbon installer: panel, node (ribbon-wings), or both, on Debian, Ubuntu,
# Fedora, Rocky/Alma/RHEL. Can also take over an existing Pterodactyl panel
# or replace Wings on an existing node, keeping all data.
#
#   Run as root. Not root? Use `sudo bash` in place of `bash`.
#   curl -sSL https://github.com/rexsystems/ribbon/releases/latest/download/install.sh | bash    # asks what you want, then does it
#
#   The same without questions:
#   curl -sSL https://github.com/rexsystems/ribbon/releases/latest/download/install.sh | bash -s -- --panel --domain panel.example.com --email you@example.com
#   bash install.sh --panel --node --database-host --domain panel.example.com --email you@example.com   # all on one machine
#   bash install.sh --panel --local-only --domain panel.example.com   # behind Cloudflare Tunnel: 127.0.0.1 + free port, no nginx
#   bash install.sh --node --panel-url https://panel.example.com --token ptla_xxx --node-id 1
#   bash install.sh --migrate-panel            # existing Pterodactyl in /var/www/pterodactyl
#   bash install.sh --migrate-node             # replace Wings, same /etc/pterodactyl/config.yml and server files
#   bash install.sh --database-host --panel-ip 203.0.113.10   # later: databases on a node whose panel is elsewhere
#   bash install.sh --update                   # update ribbon / ribbon-wings to the newest release
#
# Run with --help for every option.
set -euo pipefail

VERSION="${RIBBON_VERSION:-latest}"
REPO="${RIBBON_REPO:-rexsystems/ribbon}"
BIN_DIR="/usr/local/bin"
ENV_FILE="${RIBBON_SETUP_ENV:-/etc/ribbon/.env}"

MODE_PANEL=0
MODE_NODE=0
MIGRATE_PANEL=0
MIGRATE_NODE=0
MODE_UPDATE=0
LOCAL_ONLY=0
PORT=""
NODE_PORT=""
DOMAIN=""
EMAIL=""
SSL="auto"            # auto | yes | no
WEBSERVER="nginx"     # nginx | none
LISTEN="127.0.0.1:8100"
LISTEN_GIVEN=0
ADMIN_USER="admin"
ADMIN_EMAIL=""
ADMIN_PASSWORD=""
ADMIN_GIVEN=0
DB_NAME="panel"
DB_USER="ribbon"
DB_PASSWORD=""
DB_GIVEN=0
PANEL_URL=""
TOKEN=""
NODE_ID=""
FROM_SOURCE=0
LOCAL_BIN=""          # directory that already holds ribbon / ribbon-wings binaries
PTERO_DIR="/var/www/pterodactyl"
ASSUME_YES=0
SKIP_SYSTEMD=0
WIZARD=0
LAN=0                 # plain http on this network, no domain
NODE_DOMAIN=""
GAME_PORTS="25565-25600"
DATABASE_HOST=0
DB_ACCESS=""          # who may connect to it: local | public | IP,IP | keep (open before Ribbon came)
DATABASE_ONLY=0       # --database-host by itself, on a machine that is already set up
PANEL_IP=""           # node only: the panel's address, allowed to reach MariaDB
CLOUDFLARE=""         # dashboard | login | existing
TUNNEL_TOKEN=""
OPEN_FIREWALL=0
AUTO_NODE=0
LOCAL_IP=""
PUBLIC_IP=""

log()  { printf '\033[1;33m==>\033[0m %s\n' "$*"; }
ok()   { printf '\033[1;32m ok\033[0m %s\n' "$*"; }
warn() { printf '\033[1;31m !!\033[0m %s\n' "$*" >&2; }
die()  { warn "$*"; exit 1; }
# grep -q at the end of a pipe stops reading early, which pipefail can take for a failure.
has()  { grep "$@" >/dev/null; }

usage() {
  cat <<'EOF'
Ribbon installer

Without options it asks what you want and sets it up (--wizard does the same).

What to install (pick one or more):
  --panel                 Install the Ribbon panel (MariaDB, nginx, TLS, systemd).
  --node                  Install ribbon-wings (Docker, systemd) on this machine. With --panel
                          the node is also added to the panel and started.
  --database-host         Also let users create databases for their game servers, in MariaDB
                          on this machine. With --node, or by itself on a machine that is
                          already a node (there with --panel-ip when the panel is elsewhere).
  --database-access WHO   Who may connect to that MariaDB: local (this machine's panel and game
                          servers, the default), addresses like 203.0.113.10,198.51.100.0/24,
                          or public (opens port 3306 to the internet).
  --migrate-panel         Switch an existing Pterodactyl panel to Ribbon. Uses the same
                          database and APP_KEY, keeps all users, servers, keys and nodes.
  --migrate-node          Replace Wings with ribbon-wings, keeping /etc/pterodactyl/config.yml
                          and every server's files.
  --update                Update the installed ribbon and ribbon-wings to the newest release.

Panel options:
  --domain NAME           Public domain of the panel (required for --panel unless --local-only).
  --local-only            Only listen on 127.0.0.1 (a free port, or --port) and set up no web
                          server or certificate. For Cloudflare Tunnel or your own proxy.
  --port PORT             Port for --local-only (default: 8100, or a free one if it's taken).
                          With --node --local-only, ribbon-wings listens on 127.0.0.1:8080
                          (or --node-port) for a tunnel or proxy on the same machine.
  --node-port PORT        ribbon-wings' local port with --local-only (default: 8080).
  --lan                   No domain: plain http://IP:8100, for a home network or a test.
  --email ADDR            Email for Let's Encrypt and the first admin account.
  --ssl auto|yes|no       Get a Let's Encrypt certificate (auto = yes when --email is set).
  --webserver nginx|none  Reverse proxy to set up (default nginx).
  --listen ADDR           Address the panel listens on (default 127.0.0.1:8100).
  --admin-user NAME       First admin username (default admin).
  --admin-email ADDR      First admin email (default: --email).
  --admin-password PASS   First admin password (default: generated and printed).
  --db-name / --db-user / --db-password   Database settings (password generated if empty).
  --pterodactyl-dir DIR   Pterodactyl directory for --migrate-panel (default /var/www/pterodactyl).

Node options:
  --node-domain NAME      With --panel: the node's own address (default: the panel's domain).
                          Needed behind a tunnel, where it is a second hostname.
  --ports LIST            With --panel: ports for game servers (default 25565-25600).
  --panel-ip IP           With --database-host and no panel here: the panel's IP address, the only one from outside that may reach MariaDB.
  --panel-url URL         Panel URL, to fetch this node's configuration automatically.
  --token KEY             Application API key (ptla_...) with node read access.
  --node-id ID            Node id on the panel.

Cloudflare Tunnel (with --local-only):
  --cloudflare dashboard  Install cloudflared for a tunnel made in the Cloudflare dashboard.
                          Asks for its token, or takes it from --tunnel-token.
  --cloudflare login      Sign in with a link; the tunnel and DNS records are made for you.
  --cloudflare existing   cloudflared (or another proxy) already runs: only say what to add.
  --tunnel-token TOKEN    The tunnel's token, or the whole command the dashboard shows.

Other:
  --open-firewall         Open the ports it needs in ufw or firewalld, if one is on.
  --version TAG           Release to install (default latest).
  --from-source           Build from source with cargo instead of downloading binaries.
  --binaries DIR          Use ribbon / ribbon-wings binaries already in DIR.
  --no-systemd            Don't install systemd units (containers, custom init).
  -y, --yes               Don't ask for confirmation.
  -h, --help              Show this help.
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --panel) MODE_PANEL=1 ;;
    --node) MODE_NODE=1 ;;
    --migrate-panel) MIGRATE_PANEL=1 ;;
    --migrate-node) MIGRATE_NODE=1 ;;
    --update) MODE_UPDATE=1 ;;
    --local-only|--tunnel) LOCAL_ONLY=1 ;;
    --wizard) WIZARD=1 ;;
    --lan) LAN=1 ;;
    --node-domain) NODE_DOMAIN="$2"; shift ;;
    --ports) GAME_PORTS="$2"; shift ;;
    --database-host) DATABASE_HOST=1 ;;
    --database-access) DB_ACCESS="$2"; DATABASE_HOST=1; shift ;;
    --panel-ip) PANEL_IP="$2"; shift ;;
    --cloudflare) CLOUDFLARE="$2"; LOCAL_ONLY=1; shift ;;
    --tunnel-token) TUNNEL_TOKEN="$2"; [ -n "$CLOUDFLARE" ] || CLOUDFLARE="dashboard"; LOCAL_ONLY=1; shift ;;
    --open-firewall) OPEN_FIREWALL=1 ;;
    --port) PORT="$2"; shift ;;
    --node-port) NODE_PORT="$2"; shift ;;
    --domain) DOMAIN="$2"; shift ;;
    --email) EMAIL="$2"; shift ;;
    --ssl) SSL="$2"; shift ;;
    --webserver) WEBSERVER="$2"; shift ;;
    --listen) LISTEN="$2"; LISTEN_GIVEN=1; shift ;;
    --admin-user) ADMIN_USER="$2"; ADMIN_GIVEN=1; shift ;;
    --admin-email) ADMIN_EMAIL="$2"; ADMIN_GIVEN=1; shift ;;
    --admin-password) ADMIN_PASSWORD="$2"; ADMIN_GIVEN=1; shift ;;
    --db-name) DB_NAME="$2"; DB_GIVEN=1; shift ;;
    --db-user) DB_USER="$2"; DB_GIVEN=1; shift ;;
    --db-password) DB_PASSWORD="$2"; DB_GIVEN=1; shift ;;
    --pterodactyl-dir) PTERO_DIR="$2"; shift ;;
    --panel-url) PANEL_URL="$2"; shift ;;
    --token) TOKEN="$2"; shift ;;
    --node-id) NODE_ID="$2"; shift ;;
    --version) VERSION="$2"; shift ;;
    --from-source) FROM_SOURCE=1 ;;
    --binaries) LOCAL_BIN="$2"; shift ;;
    --no-systemd) SKIP_SYSTEMD=1 ;;
    -y|--yes) ASSUME_YES=1 ;;
    -h|--help) usage; exit 0 ;;
    *) die "Unknown option: $1 (see --help)" ;;
  esac
  shift
done

if [ "$DATABASE_HOST" = 1 ] && [ "$MODE_PANEL$MODE_NODE$MIGRATE_PANEL$MIGRATE_NODE$MODE_UPDATE$WIZARD" = "000000" ]; then DATABASE_ONLY=1; fi
has_tty() { { : </dev/tty; } 2>/dev/null; }
if [ "$MODE_PANEL$MODE_NODE$MIGRATE_PANEL$MIGRATE_NODE$MODE_UPDATE$WIZARD$DATABASE_ONLY" = "0000000" ]; then
  has_tty || { usage; exit 1; }
  WIZARD=1
fi
[ "$WIZARD" = 0 ] || has_tty || die "--wizard needs a terminal"
[ "$(id -u)" -eq 0 ] || die "Run this as root (or put sudo in front of bash if you have it)."

# A value from the panel's .env, empty when there is none.
env_value() { # key
  [ -f "$ENV_FILE" ] || return 0
  sed -n "s/^$1=//p" "$ENV_FILE" | tr -d '"' | tail -1
}

# Turns the options, given or picked in the wizard, into what the steps use.
finish_options() {
  case "$CLOUDFLARE" in ''|dashboard|login|existing) ;; *) die "--cloudflare is dashboard, login or existing" ;; esac
  [ "$LAN" = 0 ] || [ "$LOCAL_ONLY" = 0 ] || die "--lan and --local-only don't go together"
  case "$PORT$NODE_PORT" in *[!0-9]*) die "--port and --node-port must be numbers" ;; esac
  # A panel that is already installed keeps its port, so a tunnel still finds it.
  local kept; kept="$(env_value RIBBON_LISTEN | sed 's/.*://')"
  if [ "$LOCAL_ONLY" = 1 ]; then
    WEBSERVER="none"; SSL="no"
    LISTEN="127.0.0.1:${PORT:-${kept:-auto}}"
  elif [ "$LAN" = 1 ]; then
    WEBSERVER="none"; SSL="no"
    [ -n "$LOCAL_IP" ] || find_addresses
    [ -n "$DOMAIN" ] || DOMAIN="$LOCAL_IP"
    LISTEN="0.0.0.0:${PORT:-${kept:-auto}}"
  fi
  if [ "$MODE_PANEL" = 1 ]; then
    [ -n "$DOMAIN" ] || [ "$LOCAL_ONLY" = 1 ] || die "--panel needs --domain (or --local-only, or --lan)"
    # Behind a tunnel the node needs a hostname of its own.
    if [ "$MODE_NODE" = 1 ] && [ -z "$TOKEN" ]; then
      if [ "$LOCAL_ONLY" = 0 ] || [ -n "$NODE_DOMAIN" ]; then AUTO_NODE=1; fi
      if [ ! -f "$ENV_FILE" ] && [ "$AUTO_NODE" = 1 ] && [ -f "$(node_config)" ]; then
        die "This machine is already a node of another panel ($(node_config)). Install only the panel here, or move that file away first."
      fi
    fi
  fi
  [ "$DATABASE_HOST" = 0 ] || [ "$MODE_NODE" = 1 ] || die "--database-host needs --node, or no other option on a machine that is already set up"
  [ -z "$CLOUDFLARE" ] || [ "$MODE_PANEL" = 0 ] || [ -n "$DOMAIN" ] || die "--cloudflare needs --domain"
  [ -n "$ADMIN_EMAIL" ] || ADMIN_EMAIL="${EMAIL:-admin@${DOMAIN:-localhost}}"
  if [ "$SSL" = "auto" ]; then
    # Run again without --email, a panel on HTTPS stays on it.
    if { [ -n "$EMAIL" ] || has_certificate "$DOMAIN"; } && [ "$WEBSERVER" = "nginx" ]; then SSL="yes"; else SSL="no"; fi
  fi
}
command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ] || SKIP_SYSTEMD=1

# ---------------------------------------------------------------- system info
# Read os-release in a subshell: it defines VERSION, which would replace the
# release this script is asked to install.
[ -r /etc/os-release ] || die "Can't read /etc/os-release"
OS_ID="$(. /etc/os-release; printf '%s' "${ID:-}")"
OS_LIKE="$(. /etc/os-release; printf '%s' "${ID_LIKE:-}")"
PRETTY_NAME="$(. /etc/os-release; printf '%s' "${PRETTY_NAME:-$OS_ID}")"
case "${OS_ID}:${OS_LIKE}" in
  debian:*|ubuntu:*|*:*debian*) PM="apt" ;;
  fedora:*|rocky:*|almalinux:*|rhel:*|centos:*|*:*rhel*|*:*fedora*) PM="dnf" ;;
  *) die "Unsupported distribution: $PRETTY_NAME (Debian, Ubuntu, Fedora, Rocky, Alma and RHEL are supported)" ;;
esac
case "$(uname -m)" in
  x86_64|amd64) ARCH="x86_64" ;;
  aarch64|arm64) ARCH="aarch64" ;;
  armv7l|armv7*) ARCH="armv7" ;;
  armv6l|armv6*) ARCH="armv6" ;;
  i386|i486|i586|i686) ARCH="i686" ;;
  riscv64) ARCH="riscv64" ;;
  ppc64le) ARCH="ppc64le" ;;
  *) die "Unsupported CPU architecture: $(uname -m)" ;;
esac
log "Detected $PRETTY_NAME ($ARCH)"

pkg_install() {
  if [ "$PM" = apt ]; then
    # A new VPS often runs its first automatic updates right now: wait for them.
    DEBIAN_FRONTEND=noninteractive NEEDRESTART_MODE=a apt-get -o DPkg::Lock::Timeout=600 install -y -qq "$@" >/dev/null </dev/null
  else
    dnf install -y -q "$@" >/dev/null </dev/null
  fi
}
pkg_refresh_done=0
pkg_refresh() {
  [ "$pkg_refresh_done" = 1 ] && return
  if [ "$PM" = apt ]; then
    local i
    for i in 1 2 3 4 5 6; do
      apt-get update -qq >/dev/null 2>&1 && break
      [ "$i" = 6 ] && { apt-get update -qq >/dev/null || die "apt-get update failed"; }
      sleep 10
    done
  fi
  pkg_refresh_done=1
}

rand() { local s; s=$(LC_ALL=C tr -dc 'A-Za-z0-9' </dev/urandom 2>/dev/null | head -c "${1:-32}" || true); printf '%s' "$s"; }

svc_enable() { # name
  if [ "$SKIP_SYSTEMD" = 1 ]; then warn "systemd not available: start $1 yourself"; return; fi
  systemctl daemon-reload
  systemctl enable "$1" >/dev/null 2>&1 || true
  # Restart, not start: run again, the installer may have changed its settings.
  systemctl restart "$1" || warn "$1 didn't start. See: journalctl -u $1 -n 50"
}

SUMMARY=()
note() { SUMMARY+=("$(printf '%-18s %s' "$1" "$2")"); }

# ---------------------------------------------------------------- binaries
fetch_binary() { # name
  local name="$1" dest="$BIN_DIR/$1"
  if [ -n "$LOCAL_BIN" ]; then
    install -m 0755 "$LOCAL_BIN/$name" "$dest"
  elif [ "$FROM_SOURCE" = 1 ]; then
    build_from_source
    install -m 0755 "/opt/ribbon-src/target/release/$name" "$dest"
  else
    local url
    if [ "$VERSION" = latest ]; then
      url="https://github.com/$REPO/releases/latest/download/$name-linux-$ARCH"
    else
      url="https://github.com/$REPO/releases/download/$VERSION/$name-linux-$ARCH"
    fi
    log "Downloading $name ($VERSION)"
    curl -fsSL --retry 3 "$url" -o "$dest.tmp" || die "Download failed: $url (use --from-source if there is no release yet)"
    verify_checksum "$dest.tmp" "$name-linux-$ARCH"
    chmod 0755 "$dest.tmp" && mv "$dest.tmp" "$dest"
  fi
  ok "$name installed: $("$dest" --version 2>/dev/null | head -1 || echo "$dest")"
}

sums_file=""
verify_checksum() { # file asset-name
  if [ -z "$sums_file" ]; then
    sums_file="$(mktemp)"
    local url="https://github.com/$REPO/releases/latest/download/SHA256SUMS"
    [ "$VERSION" = latest ] || url="https://github.com/$REPO/releases/download/$VERSION/SHA256SUMS"
    curl -fsSL --retry 3 "$url" -o "$sums_file" || die "Couldn't download SHA256SUMS from $url"
  fi
  local want got
  want="$(awk -v n="$2" '$2 == n || $2 == "*" n { print $1 }' "$sums_file" | head -1)"
  [ -n "$want" ] || die "SHA256SUMS has no entry for $2"
  got="$(sha256sum "$1" | cut -d' ' -f1)"
  [ "$want" = "$got" ] || { rm -f "$1"; die "Checksum mismatch for $2 (expected $want, got $got)"; }
  ok "Checksum verified for $2"
}

built=0
build_from_source() {
  [ "$built" = 1 ] && return
  log "Building from source (this takes a few minutes)"
  pkg_refresh
  pkg_install git curl gcc make pkg-config
  if ! command -v npm >/dev/null 2>&1; then pkg_install nodejs npm; fi
  if ! command -v cargo >/dev/null 2>&1; then
    curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
  fi
  if [ -d /opt/ribbon-src/.git ]; then
    git -C /opt/ribbon-src pull -q
  else
    git clone -q "https://github.com/$REPO.git" /opt/ribbon-src
  fi
  (cd /opt/ribbon-src/web && npm ci --silent && npm run build --silent)
  (cd /opt/ribbon-src && cargo build --release -q -p ribbon -p ribbon-wings)
  built=1
}

# ---------------------------------------------------------------- panel
db_value() { "$MYSQL_CLI" -uroot -N -B -e "SELECT @@global.$1" 2>/dev/null || true; }

# Who can connect to MariaDB: "local" (only this machine), "all", or the address it
# listens on besides 127.0.0.1 (the given one, when that is among them).
mariadb_listens() { # address
  local list a other="local"
  case "$(db_value skip_networking)" in 1|ON) echo local; return ;; esac
  IFS=', ' read -ra list <<<"$(db_value bind_address)"
  [ "${#list[@]}" -gt 0 ] || { echo all; return; }
  for a in "${list[@]}"; do
    case "$a" in
      NULL|'*'|0.0.0.0|::) echo all; return ;;
      127.*|::1|localhost) ;;
      "${1:-}") echo "$a"; return ;;
      *) [ "$other" != local ] || other="$a" ;;
    esac
  done
  echo "$other"
}

restart_mariadb() {
  # After a few restarts in a row systemd refuses to start it at all, until this.
  systemctl reset-failed mariadb mysql mysqld >/dev/null 2>&1 || true
  systemctl restart mariadb >/dev/null 2>&1 || systemctl restart mysql >/dev/null 2>&1 || systemctl restart mysqld >/dev/null 2>&1 || return 1
  local _
  for _ in $(seq 30); do "$MYSQL_CLI" -uroot -e 'SELECT 1' >/dev/null 2>&1 && return 0; sleep 1; done
  return 1
}

# Where MariaDB listens. A file of its own, read after the distribution's. When
# MariaDB doesn't start with it, or doesn't follow it, everything goes back.
BIND_FILE=""          # the file bind_mariadb wrote
BIND_BEFORE=""        # what was in it
bind_mariadb() { # address, comment
  local d want=all
  [ "$1" = 0.0.0.0 ] || want=local
  for d in /etc/mysql/mariadb.conf.d /etc/mysql/mysql.conf.d /etc/mysql/conf.d /etc/my.cnf.d; do
    [ -d "$d" ] || continue
    BIND_FILE="$d/zz-ribbon.cnf"
    BIND_BEFORE="$(cat "$BIND_FILE" 2>/dev/null || true)"
    printf '# Ribbon installer: %s\n[mysqld]\nbind-address = %s\n' "$2" "$1" >"$BIND_FILE"
    if restart_mariadb && [ "$(mariadb_listens)" = "$want" ]; then return 0; fi
    unbind_mariadb
    return 1
  done
  return 1
}

unbind_mariadb() {
  [ -n "$BIND_FILE" ] || return 0
  if [ -n "$BIND_BEFORE" ]; then printf '%s\n' "$BIND_BEFORE" >"$BIND_FILE"; else rm -f "$BIND_FILE"; fi
  BIND_FILE=""
  restart_mariadb || { sleep 5; restart_mariadb; } || warn "MariaDB doesn't start again. See: journalctl -u mariadb -u mysql -n 50"
}

has_mariadb_server() {
  local f
  for f in mariadbd mysqld /usr/sbin/mariadbd /usr/sbin/mysqld /usr/libexec/mariadbd /usr/libexec/mysqld; do
    command -v "$f" >/dev/null 2>&1 && return 0
  done
  [ -S /run/mysqld/mysqld.sock ] || [ -S /var/lib/mysql/mysql.sock ]
}

DB_WAS_HERE=""        # 1 when MySQL/MariaDB was installed before this run
MYSQL_CLI="mysql"
# MariaDB 11 (Debian 13 and newer) ships only `mariadb`, without the old
# `mysql` name.
find_mysql_cli() { if command -v mariadb >/dev/null 2>&1; then MYSQL_CLI="mariadb"; else MYSQL_CLI="mysql"; fi; }
install_mariadb() {
  if has_mariadb_server; then
    [ -n "$DB_WAS_HERE" ] || DB_WAS_HERE=1
    find_mysql_cli
    ok "MySQL/MariaDB already installed"
  else
    if ss -ltnH 2>/dev/null | awk '{ print $4 }' | has ':3306$'; then
      die "Something else on this machine already uses port 3306, maybe a MySQL or MariaDB in Docker. MariaDB can't be installed next to it."
    fi
    DB_WAS_HERE=0
    log "Installing MariaDB"
    pkg_refresh
    pkg_install mariadb-server
    find_mysql_cli
    # On Fedora and RHEL it would listen on every address.
    [ "$SKIP_SYSTEMD" = 1 ] || bind_mariadb 127.0.0.1 "only this machine connects." || warn "Couldn't make MariaDB listen on 127.0.0.1 only"
    BIND_FILE=""
  fi
  if [ "$SKIP_SYSTEMD" = 1 ]; then
    if ! mariadb-admin ping >/dev/null 2>&1 && ! mysqladmin ping >/dev/null 2>&1; then
      if command -v mariadbd-safe >/dev/null 2>&1; then (mariadbd-safe >/dev/null 2>&1 &); else (mysqld_safe >/dev/null 2>&1 &); fi
      sleep 5
    fi
  else
    systemctl enable --now mariadb >/dev/null 2>&1 || systemctl enable --now mysql >/dev/null 2>&1 || systemctl enable --now mysqld >/dev/null 2>&1 || true
  fi
  for _ in $(seq 1 30); do
    "$MYSQL_CLI" -uroot -e 'SELECT 1' >/dev/null 2>&1 && return
    "$MYSQL_CLI" -uroot -e 'SELECT 1' 2>&1 | has -i 'access denied' && break
    sleep 1
  done
  if "$MYSQL_CLI" -uroot -e 'SELECT 1' 2>&1 | has -i 'access denied'; then
    warn "MySQL/MariaDB is running, but its root user has a password that the installer doesn't know."
    die "Put it in /root/.my.cnf (chmod 600), as two lines: [client] and password=YOUR_PASSWORD. Then run this again."
  fi
  die "MariaDB isn't answering on the local socket"
}

create_database() {
  [ -z "$DB_PASSWORD" ] && DB_PASSWORD="$(rand 32)"
  log "Creating database '$DB_NAME' and user '$DB_USER'"
  "$MYSQL_CLI" -uroot <<SQL
CREATE DATABASE IF NOT EXISTS \`$DB_NAME\` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;
CREATE USER IF NOT EXISTS '$DB_USER'@'127.0.0.1' IDENTIFIED BY '$DB_PASSWORD';
ALTER USER '$DB_USER'@'127.0.0.1' IDENTIFIED BY '$DB_PASSWORD';
GRANT ALL PRIVILEGES ON \`$DB_NAME\`.* TO '$DB_USER'@'127.0.0.1' WITH GRANT OPTION;
FLUSH PRIVILEGES;
SQL
}

write_panel_unit() {
  [ "$SKIP_SYSTEMD" = 1 ] && return
  id ribbon >/dev/null 2>&1 || useradd --system --home /var/lib/ribbon --shell /usr/sbin/nologin ribbon
  mkdir -p /var/lib/ribbon && chown ribbon: /var/lib/ribbon && chmod 0750 /var/lib/ribbon
  chown root:ribbon "$ENV_FILE" && chmod 0640 "$ENV_FILE"
  cat >/etc/systemd/system/ribbon.service <<EOF
[Unit]
Description=Ribbon panel
After=network-online.target mariadb.service mysql.service
Wants=network-online.target

[Service]
User=ribbon
Group=ribbon
Environment=RIBBON_ENV=$ENV_FILE
ExecStart=$BIN_DIR/ribbon serve
Restart=always
RestartSec=3
LimitNOFILE=65536
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
ReadWritePaths=/var/lib/ribbon

[Install]
WantedBy=multi-user.target
EOF
  # One-click updates from Admin > Updates: the panel (unprivileged) drops a
  # request file and systemd runs the update as root.
  mkdir -p /var/lib/ribbon/update && chown ribbon: /var/lib/ribbon/update && chmod 0750 /var/lib/ribbon/update
  cat >/etc/systemd/system/ribbon-update.path <<EOF
[Unit]
Description=Watch for Ribbon panel update requests

[Path]
PathExists=/var/lib/ribbon/update/request
Unit=ribbon-update.service

[Install]
WantedBy=multi-user.target
EOF
  cat >/etc/systemd/system/ribbon-update.service <<EOF
[Unit]
Description=Update the Ribbon panel to a new release

[Service]
Type=oneshot
Environment=RIBBON_ENV=$ENV_FILE
ExecStart=$BIN_DIR/ribbon update --from-request /var/lib/ribbon/update
EOF
  systemctl daemon-reload
  systemctl enable --now ribbon-update.path >/dev/null 2>&1 || warn "Couldn't enable ribbon-update.path (one-click updates stay off)"
}

# SELinux (Fedora, Rocky, Alma, RHEL) stops nginx from connecting to the panel otherwise.
allow_nginx_proxy() {
  command -v getenforce >/dev/null 2>&1 && [ "$(getenforce)" != Disabled ] || return 0
  setsebool -P httpd_can_network_connect 1 || warn "Couldn't let nginx connect to the panel in SELinux: run setsebool -P httpd_can_network_connect 1"
}

setup_nginx() {
  [ "$WEBSERVER" = nginx ] || return 0
  log "Setting up nginx for $DOMAIN"
  pkg_refresh
  command -v nginx >/dev/null 2>&1 || pkg_install nginx
  allow_nginx_proxy
  local conf_dir="/etc/nginx/conf.d" conf
  [ -d /etc/nginx/sites-available ] && conf_dir="/etc/nginx/sites-available"
  conf="$conf_dir/ribbon.conf"
  local listen6="    listen [::]:80;"
  [ -s /proc/net/if_inet6 ] || listen6="    # no IPv6 on this machine"
  cat >"$conf" <<EOF
# Ribbon panel. Generated by the Ribbon installer.
server {
    listen 80;
$listen6
    server_name $DOMAIN;
    client_max_body_size 100m;

    location / {
        proxy_pass http://$LISTEN;
        proxy_http_version 1.1;
        proxy_set_header Host \$host;
        proxy_set_header X-Real-IP \$remote_addr;
        proxy_set_header X-Forwarded-For \$proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto \$scheme;
        proxy_set_header Upgrade \$http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_read_timeout 300s;
    }
}
EOF
  if [ "$conf_dir" = "/etc/nginx/sites-available" ]; then
    ln -sf "$conf" /etc/nginx/sites-enabled/ribbon.conf
    rm -f /etc/nginx/sites-enabled/default
  fi
  nginx -t >/dev/null 2>&1 || die "nginx rejected the configuration: $(nginx -t 2>&1 | tail -2)"
  if [ "$SKIP_SYSTEMD" = 1 ]; then nginx -s reload 2>/dev/null || nginx; else systemctl enable --now nginx >/dev/null 2>&1; systemctl reload nginx; fi
  if [ "$SSL" = yes ]; then get_certificate "$DOMAIN" nginx; fi
}

install_certbot() {
  command -v certbot >/dev/null 2>&1 && { [ "$1" != nginx ] || certbot plugins 2>/dev/null | has nginx; } && return
  pkg_refresh
  # Rocky, Alma and RHEL have certbot in EPEL.
  case "$OS_ID" in
    rocky|almalinux|centos) pkg_install epel-release ;;
    rhel) pkg_install "https://dl.fedoraproject.org/pub/epel/epel-release-latest-$(rpm -E %rhel).noarch.rpm" ;;
  esac
  pkg_install certbot
  if [ "$1" = nginx ]; then pkg_install python3-certbot-nginx; fi
  # The packages for Fedora and RHEL leave renewal off.
  [ "$SKIP_SYSTEMD" = 1 ] || systemctl enable --now certbot-renew.timer >/dev/null 2>&1 || true
}

has_certificate() { [ -s "/etc/letsencrypt/live/$1/fullchain.pem" ]; }

# get_certificate DOMAIN nginx|only. "nginx" also turns HTTPS on in the nginx site.
# In the wizard you can fix DNS and try again; otherwise a failure is a warning.
get_certificate() {
  local domain="$1" args=() out answer
  install_certbot "$2"
  if [ "$2" = nginx ]; then args=(--nginx --redirect)
  elif command -v nginx >/dev/null 2>&1 && certbot plugins 2>/dev/null | has nginx; then args=(certonly --nginx)
  else args=(certonly --standalone); fi
  if [ -n "$EMAIL" ]; then args+=(-m "$EMAIL"); else args+=(--register-unsafely-without-email); fi
  while true; do
    log "Requesting a Let's Encrypt certificate for $domain"
    if out="$(certbot "${args[@]}" --non-interactive --agree-tos --keep-until-expiring -d "$domain" 2>&1 </dev/null)"; then
      ok "Certificate installed, it renews by itself"
      return 0
    fi
    warn "Let's Encrypt didn't give a certificate for $domain:"
    printf '%s\n' "$out" | grep -iE 'detail|error|problem|too many' | head -5 | sed 's/^ */      /' >&2
    if [ "$WIZARD" = 0 ]; then
      warn "Usually DNS doesn't point here yet, or port 80 is closed. Fix that and run this installer again."
      return 1
    fi
    say "Check that $domain points to ${PUBLIC_IP:-this machine} (in Cloudflare: DNS only, grey cloud)"
    say "and that port 80 is open, also in your provider's firewall."
    choose answer "What now?" "retry|Try again" "skip|Go on without HTTPS for now"
    [ "$answer" = retry ] || return 1
  done
}

# It fills the database with the default eggs the first time, which takes a moment.
wait_for_panel() {
  [ "$SKIP_SYSTEMD" = 0 ] || return 0
  local i host="${LISTEN%:*}"
  case "$host" in 0.0.0.0|"[::]"|"") host=127.0.0.1 ;; esac
  for i in $(seq 60); do
    if curl -fsS -o /dev/null --max-time 3 "http://$host:${LISTEN##*:}/api/ribbon/config" 2>/dev/null; then ok "Panel running on http://$LISTEN"; return 0; fi
    sleep 1
  done
  warn "The panel isn't answering. Its last messages:"
  journalctl -u ribbon -n 8 --no-pager -o cat 2>/dev/null | cut -c1-300 | sed 's/^/      /' >&2 || true
  return 1
}

install_panel() {
  local scheme="http" url
  [ "$SSL" = yes ] && scheme="https"
  fetch_binary ribbon
  mkdir -p /etc/ribbon
  # Run again, the panel keeps the database it has: another name, or Pterodactyl's
  # after a move, would otherwise be swapped for a new, empty one.
  local keep_db=0 db_host; db_host="$(env_value DB_HOST)"
  if [ "$DB_GIVEN" = 0 ] && [ -n "$(env_value DB_DATABASE)" ]; then
    case "$db_host" in 127.*|localhost|::1|"") install_mariadb ;; esac
    if "$BIN_DIR/ribbon" --env "$ENV_FILE" check >/dev/null 2>&1; then
      keep_db=1; ok "Keeping the panel's database ($(env_value DB_DATABASE))"
    elif [ "$db_host" != 127.0.0.1 ] || [ "$(env_value DB_DATABASE)" != "$DB_NAME" ] || [ "$(env_value DB_USERNAME)" != "$DB_USER" ]; then
      die "The panel's database in $ENV_FILE doesn't answer. Check it with: ribbon --env $ENV_FILE check. For another one, use --db-name, --db-user and --db-password."
    fi
  fi
  if [ "$keep_db" = 0 ]; then install_mariadb; create_database; fi
  # Behind a tunnel the public address is the tunnel's hostname, served over HTTPS.
  if [ "$LAN" = 0 ] && [ -n "$DOMAIN" ]; then
    url="$scheme://$DOMAIN"
    [ "$LOCAL_ONLY" = 1 ] && url="https://$DOMAIN"
  else
    url="http://127.0.0.1"
  fi
  if [ "$keep_db" = 1 ]; then
    "$BIN_DIR/ribbon" --env "$ENV_FILE" env:set APP_URL "$url" >/dev/null
    "$BIN_DIR/ribbon" --env "$ENV_FILE" env:set RIBBON_LISTEN "$LISTEN" >/dev/null
  else
    # In the environment, so other users don't see it in the process list.
    RIBBON_DB_PASSWORD="$DB_PASSWORD" "$BIN_DIR/ribbon" setup --path "$ENV_FILE" --url "$url" --listen "$LISTEN" \
      --db-host 127.0.0.1 --db-name "$DB_NAME" --db-user "$DB_USER" >/dev/null
  fi
  # setup turns "auto" into a free port; read back what it picked.
  LISTEN="$(sed -n 's/^RIBBON_LISTEN=//p' "$ENV_FILE" | tr -d '"' | tail -1)"
  if [ "$LAN" = 1 ] || [ -z "$DOMAIN" ]; then
    url="http://$LISTEN"
    [ "$LAN" = 1 ] && url="http://$DOMAIN:${LISTEN##*:}"
    "$BIN_DIR/ribbon" --env "$ENV_FILE" env:set APP_URL "$url" >/dev/null
  fi
  # Trust the local reverse proxy for the client IP.
  grep -q '^TRUSTED_PROXIES=' "$ENV_FILE" || echo 'TRUSTED_PROXIES=127.0.0.1' >>"$ENV_FILE"
  "$BIN_DIR/ribbon" --env "$ENV_FILE" migrate
  [ -z "$ADMIN_PASSWORD" ] && ADMIN_PASSWORD="$(rand 20)"
  local made=1
  # A panel that has users needs no admin that nobody asked for.
  if [ "$keep_db" = 1 ] && [ "$ADMIN_GIVEN" = 0 ] && "$BIN_DIR/ribbon" --env "$ENV_FILE" check 2>/dev/null | has '([1-9][0-9]* users)'; then made=0
  else "$BIN_DIR/ribbon" --env "$ENV_FILE" user:make --email "$ADMIN_EMAIL" --username "$ADMIN_USER" \
    --password "$ADMIN_PASSWORD" --admin >/dev/null 2>&1 || { made=0; warn "Admin user not created (it may already exist)"; }
  fi
  setup_nginx || true
  if [ "$SSL" = yes ] && ! has_certificate "$DOMAIN"; then
    # Without a certificate https:// wouldn't open at all.
    SSL="no"; url="http://$DOMAIN"
    "$BIN_DIR/ribbon" --env "$ENV_FILE" env:set APP_URL "$url" >/dev/null
    note "HTTPS" "off for now. Run this installer again once $DOMAIN points here."
  fi
  write_panel_unit
  svc_enable ribbon
  wait_for_panel || true
  note "Panel" "$url"
  if [ "$made" = 1 ]; then note "Admin login" "$ADMIN_USER / $ADMIN_PASSWORD"; else note "Admin login" "unchanged"; fi
  if [ "$LOCAL_ONLY" = 1 ]; then
    [ -n "$CLOUDFLARE" ] || note "Tunnel or proxy" "point it at http://$LISTEN (only reachable from this machine)"
    note "Change address" "ribbon listen --local [--port N] [--url https://panel.example.com]"
  fi
  note "Config file" "$ENV_FILE"
  note "Updates" "Admin > Updates, or: ribbon update"
}

# ---------------------------------------------------------------- migration
# Pterodactyl's schedule:run line, wherever its guide or an install script put it.
pterodactyl_cron() { # off|on
  local u f edit tmp line
  if [ "$1" = off ]; then line='^[^#].*artisan schedule:run'; edit='s|^\([^#].*artisan schedule:run.*\)$|# disabled by ribbon: \1|'
  else line='^# disabled by ribbon: .*artisan schedule:run'; edit='s|^# disabled by ribbon: \(.*artisan schedule:run.*\)$|\1|'; fi
  tmp="$(mktemp)"
  for u in root www-data nginx apache pterodactyl; do
    id "$u" >/dev/null 2>&1 || continue
    crontab -u "$u" -l >"$tmp" 2>/dev/null || continue
    has "$line" <"$tmp" || continue
    sed "$edit" "$tmp" | crontab -u "$u" -
    ok "Turned $1 Pterodactyl's schedule:run cron job ($u's crontab)"
  done
  for f in /etc/crontab /etc/cron.d/*; do
    [ -f "$f" ] && has "$line" <"$f" || continue
    # Written in place: cron ignores files whose owner or mode changed.
    sed "$edit" "$f" >"$tmp" && cat "$tmp" >"$f"
    ok "Turned $1 Pterodactyl's schedule:run cron job ($f)"
  done
  rm -f "$tmp"
}

migrate_panel() {
  [ -f "$PTERO_DIR/.env" ] || die "No Pterodactyl install at $PTERO_DIR (use --pterodactyl-dir)"
  log "Taking over the Pterodactyl panel in $PTERO_DIR"
  if [ "$ASSUME_YES" != 1 ] && [ -t 0 ]; then
    read -r -p "Ribbon will use the same database and stop Pterodactyl's queue worker and cron job. Continue? [y/N] " a
    [[ "$a" =~ ^[Yy] ]] || die "Cancelled"
  fi
  # Run again after a move that worked: Ribbon is the panel now, with settings of its
  # own. (One that didn't work leaves the service disabled.)
  local moved=0 key
  key="$(sed -n 's/^APP_KEY=//p' "$PTERO_DIR/.env" | tr -d "\"'" | tail -1)"
  if [ -n "$key" ] && [ "$(env_value APP_KEY)" = "$key" ] && [ "$SKIP_SYSTEMD" = 0 ] && systemctl is-enabled --quiet ribbon 2>/dev/null; then moved=1; fi
  fetch_binary ribbon
  mkdir -p /etc/ribbon
  if [ "$moved" = 1 ]; then
    ok "Ribbon already took over here: keeping $ENV_FILE"
    [ "$LISTEN_GIVEN" = 0 ] || "$BIN_DIR/ribbon" --env "$ENV_FILE" env:set RIBBON_LISTEN "$LISTEN" >/dev/null
  else
    "$BIN_DIR/ribbon" import-pterodactyl --from "$PTERO_DIR" --to "$ENV_FILE" --listen "$LISTEN"
  fi
  LISTEN="$(sed -n 's/^RIBBON_LISTEN=//p' "$ENV_FILE" | tr -d '"' | tail -1)"
  # Check the schema and connection before touching anything else.
  "$BIN_DIR/ribbon" --env "$ENV_FILE" migrate --no-seed
  # Ribbon runs schedules itself: stop Pterodactyl's worker and cron so nothing runs twice.
  local had_queue=0
  if [ "$SKIP_SYSTEMD" = 0 ] && systemctl is-active --quiet pteroq; then had_queue=1; fi
  if [ "$SKIP_SYSTEMD" = 0 ]; then
    systemctl disable --now pteroq >/dev/null 2>&1 || true
    [ "$had_queue" = 0 ] || ok "Stopped pteroq.service"
  fi
  pterodactyl_cron off
  write_panel_unit
  svc_enable ribbon
  # Visitors still reach Pterodactyl here, so a panel that doesn't start costs nothing.
  if ! wait_for_panel; then
    # Visitors come here since the first time, so there is nothing to give back.
    [ "$moved" = 0 ] || die "Ribbon isn't answering. Pterodactyl stays off, since your website already goes to Ribbon: see journalctl -u ribbon -n 50. It keeps trying to start."
    systemctl disable --now ribbon >/dev/null 2>&1 || true
    if [ "$had_queue" = 1 ]; then systemctl enable --now pteroq >/dev/null 2>&1 && ok "Started pteroq.service again" || true; fi
    pterodactyl_cron on || warn "Couldn't turn Pterodactyl's cron job on again: check crontab -e"
    die "Ribbon didn't start, so Pterodactyl stays in charge: your website, queue worker and cron job are as before. Fix the problem above (journalctl -u ribbon -n 50) and run this again."
  fi
  allow_nginx_proxy
  # Point the existing nginx site at Ribbon, keeping a backup.
  local site=""
  for f in /etc/nginx/sites-available/pterodactyl.conf /etc/nginx/conf.d/pterodactyl.conf; do [ -f "$f" ] && site="$f"; done
  if [ -n "$site" ] && has -F "proxy_pass http://$LISTEN;" "$site"; then
    ok "nginx already sends visitors to Ribbon ($site)"
  elif [ -n "$site" ]; then
    # The backup is Pterodactyl's own file: a later run must not put Ribbon's over it.
    local before; before="$(mktemp)"
    cat "$site" >"$before"
    has 'proxy_pass http://' <"$site" && [ -f "$site.pterodactyl-backup" ] || cp "$site" "$site.pterodactyl-backup"
    python3 - "$site" "$LISTEN" <<'PY' || warn "Couldn't rewrite $site; point it at http://$LISTEN yourself"
import re, sys
path, listen = sys.argv[1], sys.argv[2]
s = open(path).read()
block = ("location / {\n        proxy_pass http://%s;\n        proxy_http_version 1.1;\n"
         "        proxy_set_header Host $host;\n        proxy_set_header X-Real-IP $remote_addr;\n"
         "        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;\n"
         "        proxy_set_header X-Forwarded-Proto $scheme;\n        proxy_read_timeout 300s;\n    }") % listen
# Drop PHP handling and replace the main location block.
s = re.sub(r"location ~ \\\.php\$ \{.*?\n    \}", "", s, flags=re.S)
s = re.sub(r"location / \{.*?\n    \}", block, s, count=1, flags=re.S)
s = re.sub(r"\n\s*root /var/www/pterodactyl/public;", "", s)
s = re.sub(r"\n\s*index index\.html index\.htm index\.php;", "", s)
open(path, "w").write(s)
PY
    nginx -t >/dev/null 2>&1 && { [ "$SKIP_SYSTEMD" = 1 ] && nginx -s reload || systemctl reload nginx; ok "nginx now sends $site to Ribbon (backup: $site.pterodactyl-backup)"; } \
      || { cat "$before" >"$site"; warn "nginx rejected the new config, restored the original. Point it at http://$LISTEN yourself."; }
    rm -f "$before"
  else
    warn "No Pterodactyl nginx site found. Point your web server at http://$LISTEN"
  fi
  ok "Done. Your users, servers, API keys and nodes keep working. Pterodactyl's files are untouched in $PTERO_DIR."
}

# ---------------------------------------------------------------- node
docker_ready() {
  [ "$SKIP_SYSTEMD" = 0 ] || return 0
  local i
  for i in $(seq 15); do docker info >/dev/null 2>&1 && return 0; sleep 2; done
  warn "Docker is installed but doesn't run. Its last messages:"
  journalctl -u docker -n 40 --no-pager -o cat 2>/dev/null | grep -iE 'fail|error' | tail -4 | cut -c1-400 | sed 's/^/      /' >&2 || true
  die "Game servers need Docker. Fix it (journalctl -u docker), then run this installer again: it goes on from here."
}

install_docker() {
  if command -v docker >/dev/null 2>&1; then
    # podman-docker installs a `docker` command that is Podman, which the daemon can't use.
    if docker --version 2>/dev/null | has -i podman; then
      die "The docker command on this machine is Podman (podman-docker). ribbon-wings needs Docker Engine: remove podman-docker and run this again."
    fi
    ok "Docker already installed"
    if [ "$SKIP_SYSTEMD" = 0 ] && ! docker info >/dev/null 2>&1; then
      systemctl enable --now docker >/dev/null 2>&1 || warn "Docker is installed but not running, and docker.service couldn't be started"
    fi
    return
  fi
  log "Installing Docker"
  pkg_refresh
  if [ "$PM" = apt ]; then pkg_install docker.io || curl -fsSL https://get.docker.com | sh >/dev/null
  # Left to choose, dnf may bring the old iptables, which newer kernels have no modules for.
  else pkg_install iptables-nft moby-engine 2>/dev/null || curl -fsSL https://get.docker.com | sh >/dev/null; fi
  command -v docker >/dev/null 2>&1 || die "Docker couldn't be installed. Install Docker Engine (https://docs.docker.com/engine/install/) and run this again."
  [ "$SKIP_SYSTEMD" = 1 ] || systemctl enable --now docker >/dev/null 2>&1 || warn "docker.service didn't start. See: journalctl -u docker -n 50"
}

# A new node keeps its configuration in /etc/ribbon-wings. A Wings node, or a
# node installed before that, keeps /etc/pterodactyl: nothing is moved, and
# ribbon-wings looks in the same two places in the same order.
node_config() {
  if [ -f /etc/ribbon-wings/config.yml ] || [ ! -f /etc/pterodactyl/config.yml ]; then
    echo /etc/ribbon-wings/config.yml
  else
    echo /etc/pterodactyl/config.yml
  fi
}

write_node_unit() {
  [ "$SKIP_SYSTEMD" = 1 ] && return
  # Docker from snap or elsewhere has no docker.service, and a unit that
  # requires it would never start.
  local after="After=docker.service network-online.target" requires="Requires=docker.service
PartOf=docker.service"
  if ! systemctl cat docker.service >/dev/null 2>&1; then
    after="After=network-online.target"; requires=""
    warn "No docker.service on this machine: ribbon-wings.service won't wait for Docker"
  fi
  cat >/etc/systemd/system/ribbon-wings.service <<EOF
[Unit]
Description=Ribbon Wings node daemon (Ribbon)
$after
Wants=network-online.target
$requires

[Service]
User=root
WorkingDirectory=$(dirname "$(node_config)")
LimitNOFILE=4096
PIDFile=/var/run/wings/daemon.pid
ExecStart=$BIN_DIR/ribbon-wings
Restart=on-failure
StartLimitInterval=180
StartLimitBurst=30
RestartSec=5s

[Install]
WantedBy=multi-user.target
EOF
}

# This machine's addresses: LOCAL_IP on its network card, PUBLIC_IP as the
# internet sees it (the same on most VPSes, different behind a router).
find_addresses() {
  LOCAL_IP="$(ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -1 || true)"
  [ -n "$LOCAL_IP" ] || LOCAL_IP="$(hostname -I 2>/dev/null | awk '{ print $1 }' || true)"
  PUBLIC_IP="$(curl -4 -fsS --max-time 6 https://one.one.one.one/cdn-cgi/trace 2>/dev/null | sed -n 's/^ip=//p' || true)"
  [ -n "$PUBLIC_IP" ] || PUBLIC_IP="$(curl -4 -fsS --max-time 6 https://api.ipify.org 2>/dev/null || true)"
  [ -n "$LOCAL_IP" ] || LOCAL_IP="127.0.0.1"
}

# Adds this machine to the panel installed next to it, and writes its config.yml.
NODE_FQDN=""
NODE_LISTEN=""        # where ribbon-wings answers on this machine
make_local_node() { # config.yml
  local cfg="$1" scheme="http" port="${NODE_PORT:-8080}" args=() uuid tmp
  NODE_LISTEN="http://127.0.0.1:$port"
  if [ "$LOCAL_ONLY" = 1 ]; then
    NODE_FQDN="$NODE_DOMAIN"; scheme="https"
    args+=(--daemon-port 443 --local-port "$port")
  else
    NODE_FQDN="${NODE_DOMAIN:-$DOMAIN}"
    if [ "$SSL" = yes ]; then
      if ! has_certificate "$NODE_FQDN"; then get_certificate "$NODE_FQDN" only || true; fi
      if has_certificate "$NODE_FQDN"; then
        scheme="https"; NODE_LISTEN="https://127.0.0.1:$port"
        restart_node_on_renewal
      else
        warn "No certificate for $NODE_FQDN: browsers won't open the console of servers on this node until it has one. Run this installer again once DNS is right."
      fi
    fi
    args+=(--daemon-port "$port")
  fi
  # What game servers may use: all memory but 1 GB, 90% of the free disk.
  local memory disk
  memory=$(( $(awk '/^MemTotal:/ { print $2 }' /proc/meminfo) / 1024 - 1024 ))
  [ "$memory" -ge 512 ] || memory=512
  mkdir -p /var/lib
  disk=$(( $(df -Pk /var/lib | awk 'NR == 2 { print $4 }') / 1024 * 9 / 10 ))
  [ "$disk" -ge 1024 ] || disk=1024
  [ -n "$LOCAL_IP" ] || find_addresses
  # Players see the public address when the machine itself only has a private one.
  local alias=""
  if [ "$LAN" = 0 ] && [ -n "$PUBLIC_IP" ] && [ "$PUBLIC_IP" != "$LOCAL_IP" ]; then alias="$PUBLIC_IP"; fi
  [ -z "$alias" ] || args+=(--alias "$alias")
  if [ -f "$cfg" ]; then
    uuid="$(sed -n 's/^uuid: *//p' "$cfg" | tr -d "'\"" | head -1)"
    [ -z "$uuid" ] || args+=(--uuid "$uuid")
  fi
  log "Adding this machine to the panel as a node"
  tmp="$(mktemp -d)"
  "$BIN_DIR/ribbon" --env "$ENV_FILE" node:make --name "$(node_name)" --fqdn "$NODE_FQDN" --scheme "$scheme" \
    --memory "$memory" --disk "$disk" --ip "$LOCAL_IP" --ports "$GAME_PORTS" --config-out "$tmp/node.json" "${args[@]}" \
    || { rm -rf "$tmp"; die "The node couldn't be added to the panel"; }
  "$BIN_DIR/ribbon-wings" --config "$cfg" configure --from "$tmp/node.json" --override >/dev/null \
    || { rm -rf "$tmp"; die "The node's configuration couldn't be written to $cfg"; }
  rm -rf "$tmp"
  ok "Wrote $cfg"
  note "Node" "$NODE_FQDN ($memory MB memory, $disk MB disk for game servers)"
  note "Game ports" "$GAME_PORTS on ${alias:-$LOCAL_IP}"
}

node_name() {
  local n; n="$(hostname -s 2>/dev/null | tr -cd 'A-Za-z0-9 ._-' | cut -c1-60 || true)"
  printf '%s' "${n:-node}"
}

# ribbon-wings reads its certificate when it starts. Game servers keep running
# while it restarts.
restart_node_on_renewal() {
  mkdir -p /etc/letsencrypt/renewal-hooks/deploy
  cat >/etc/letsencrypt/renewal-hooks/deploy/ribbon-wings.sh <<'HOOK'
#!/bin/sh
# Written by the Ribbon installer: load the renewed certificate.
systemctl try-restart ribbon-wings.service
HOOK
  chmod 0755 /etc/letsencrypt/renewal-hooks/deploy/ribbon-wings.sh
}

# On the panel's own machine the node starts together with the panel (and the
# tunnel in front of it), so it keeps trying until the panel answers.
write_node_dropin() {
  [ "$SKIP_SYSTEMD" = 0 ] || return 0
  mkdir -p /etc/systemd/system/ribbon-wings.service.d
  cat >/etc/systemd/system/ribbon-wings.service.d/panel.conf <<'EOF2'
# Written by the Ribbon installer: the panel runs on this machine too.
[Unit]
After=ribbon.service nginx.service cloudflared.service
StartLimitIntervalSec=0

[Service]
StartLimitInterval=0
EOF2
}

install_node() {
  install_docker
  docker_ready
  fetch_binary ribbon-wings
  local cfg; cfg="$(node_config)"
  mkdir -p "$(dirname "$cfg")" /var/run/wings
  if [ "$AUTO_NODE" = 1 ]; then
    make_local_node "$cfg"
    reach_own_domain
    write_node_dropin
  elif [ -n "$PANEL_URL" ] && [ -n "$TOKEN" ] && [ -n "$NODE_ID" ]; then
    local listen_args=() np=""
    if [ "$LOCAL_ONLY" = 1 ]; then
      np="${NODE_PORT:-}"
      [ -z "$np" ] && [ "$MODE_PANEL" = 0 ] && np="$PORT"
      [ -z "$np" ] && np=8080
      listen_args=(--listen "127.0.0.1:$np")
    fi
    "$BIN_DIR/ribbon-wings" configure --panel-url "$PANEL_URL" --token "$TOKEN" --node "$NODE_ID" --override "${listen_args[@]}" >/dev/null \
      || die "Couldn't get this node's configuration from $PANEL_URL"
    ok "Fetched this node's configuration from $PANEL_URL"
    if [ "$LOCAL_ONLY" = 1 ]; then
      NODE_LISTEN="http://127.0.0.1:$np"
      if [ -z "$CLOUDFLARE" ]; then
        note "Tunnel or proxy" "point the node's hostname at $NODE_LISTEN"
        note "In the panel" "set that hostname in the node's Settings and turn on \"Cloudflare Tunnel, or a proxy on the node itself\""
      fi
    fi
    node_certificate "$cfg"
    note "Node" "connected to $PANEL_URL"
  elif [ -f "$cfg" ]; then
    ok "Keeping the existing $cfg"
  else
    warn "No $cfg yet. Copy it from the panel (Admin > Nodes > Configuration) or rerun with --panel-url, --token and --node-id."
  fi
  write_node_unit
  if [ -f "$cfg" ]; then
    svc_enable ribbon-wings
    [ -z "$NODE_LISTEN" ] || wait_for_node
  fi
  ok "Node installed"
}

# A node on https reads its certificate from /etc/letsencrypt: get it if it isn't there.
node_certificate() { # config.yml
  local cert domain
  cert="$(sed -n '/^api:/,/^[a-z]/ s/^ *cert: *//p' "$1" | tr -d "'\"" | head -1)"
  sed -n '/^api:/,/^[a-z]/p' "$1" | grep -A1 '^  ssl:' | has 'enabled: true' || return 0
  domain="$(printf '%s' "$cert" | sed -n 's|^/etc/letsencrypt/live/\([^/]*\)/fullchain.pem$|\1|p')"
  [ -n "$domain" ] || return 0
  if ! has_certificate "$domain"; then get_certificate "$domain" only || true; fi
  if has_certificate "$domain"; then restart_node_on_renewal; fi
}

# Behind some home routers a machine can't open its own public address. The
# panel is right here, so point its name at this machine.
reach_own_domain() {
  [ "$LOCAL_ONLY$LAN" = "00" ] || return 0
  local h
  for h in "$DOMAIN" "$NODE_FQDN"; do
    grep -qwF "$h" /etc/hosts && continue
    curl -sk -o /dev/null --max-time 8 "http://$h/" && continue
    printf '127.0.0.1 %s # Ribbon installer: this machine cannot open its own public address\n' "$h" >>/etc/hosts
    ok "Pointed $h at this machine in /etc/hosts"
  done
}

wait_for_node() {
  [ "$SKIP_SYSTEMD" = 0 ] || return 0
  local i
  for i in $(seq 45); do
    if curl -sk -o /dev/null --max-time 3 "$NODE_LISTEN/"; then ok "ribbon-wings is running"; NODE_UP=1; return 0; fi
    sleep 2
  done
  warn "ribbon-wings isn't answering yet. Its last messages:"
  journalctl -u ribbon-wings -n 8 --no-pager -o cat 2>/dev/null | cut -c1-300 | sed 's/^/      /' >&2 || true
  note "Node not running" "it keeps trying. See: journalctl -u ribbon-wings -f"
}
NODE_UP=0

# ---------------------------------------------------------------- database host
# MariaDB on this machine for game servers. They connect from Docker's network,
# so MariaDB has to listen beyond 127.0.0.1; a firewall table of its own keeps
# port 3306 closed to everyone else, whatever other firewall runs here.
#
# Until the panel has the database host, every step can be undone: a MariaDB that
# others use too must not be left half changed.
DBHOST_PENDING=0
DATABASE_NFT="/etc/ribbon/mariadb.nft"
DATABASE_UNIT="/etc/systemd/system/ribbon-mariadb-firewall"
DATABASE_DROPIN="/etc/systemd/system/nftables.service.d/ribbon-mariadb.conf"
DBHOST_USERS=()       # accounts made by this run
FIREWALL_BEFORE=""
FIREWALL_CHANGED=0
setup_database_host() {
  local addr hosts=() password allowed="" closed=0 listens port user="ribbon_host" h nw now access args old
  log "Setting up MariaDB for game servers"
  if [ "$AUTO_NODE" = 1 ]; then
    # The address of this machine on the game servers' network.
    nw="$(sed -n '/^docker:/,/^[a-z]/ s/^    name: *//p' "$(node_config)" 2>/dev/null | tr -d "'\"" | head -1 || true)"
    addr="$(docker network inspect "${nw:-ribbon_nw}" -f '{{ range .IPAM.Config }}{{ println .Gateway }}{{ end }}' 2>/dev/null | sed -n '/^[0-9][0-9.]*$/{p;q}' || true)"
    [ -n "$addr" ] || addr="$(sed -n 's/^ *interface: *//p' "$(node_config)" | tr -d "'\"" | head -1)"
    [ -n "$addr" ] || addr="172.18.0.1"
    if [ "$DATABASE_ONLY" = 1 ] && ! on_this_machine "$addr"; then
      die "The game servers' Docker network isn't there yet. Start the node first (systemctl start ribbon-wings), then run this again."
    fi
  else
    [ -n "$LOCAL_IP" ] || find_addresses
    if [ -z "$PANEL_IP" ]; then warn "--database-host needs --panel-ip when the panel is on another machine. Skipped."; return 0; fi
    addr="${PUBLIC_IP:-$LOCAL_IP}"; allowed="$PANEL_IP,$addr"
  fi
  # Ask before anything is installed; a MariaDB that is here has to run first, to see how it's set.
  has_mariadb_server || ask_database_access_once
  install_mariadb
  ask_database_access_once
  now="$(database_access_now)"
  if [ "$now" = keep ] && [ "$DB_WAS_HERE" = 0 ]; then now=""; fi
  access="${DB_ACCESS:-${now:-local}}"
  if [ "$access" = keep ] && [ "$now" != keep ]; then access="${now:-local}"; fi
  if [ "${RIBBON_SETUP_WORKING:-0}" = 1 ] && [ "$access" = "$now" ]; then
    refresh_database_firewall
    ok "The database host already works like that. Nothing was changed."
    return 0
  fi
  DBHOST_PENDING=1

  port="$(db_value port)"; [ "${port:-0}" != 0 ] || port=3306
  listens="$(mariadb_listens "$addr")"
  if [ "$access" = public ]; then
    h="$("$MYSQL_CLI" -uroot -N -B -e "SELECT CONCAT(user, '@', host) FROM mysql.user WHERE authentication_string = '' AND plugin IN ('', 'mysql_native_password', 'caching_sha2_password') AND host LIKE '%\\%%' LIMIT 1" 2>/dev/null || true)"
    if [ -n "$h" ]; then
      database_host_failed "The account $h in MariaDB has no password: opened to the internet, anyone could use it. Give it a password or remove it first."; return 0
    fi
  fi
  if [ "$access" = keep ]; then
    # Someone set this up on purpose: don't cut off what already uses it.
    ok "MariaDB already accepts connections from outside, leaving that as it is"
    [ "$listens" = all ] || addr="$listens"
  else
    if ! close_database_port "$port" "$allowed" "$access"; then
      database_host_failed "Couldn't set the firewall for port $port, so MariaDB stays as it was."; return 0
    fi
    if [ "$listens" != all ] && ! bind_mariadb 0.0.0.0 "game servers connect from Docker. $DATABASE_NFT decides who else reaches port $port."; then
      database_host_failed "MariaDB didn't restart with the new setting."; return 0
    fi
    closed=1
    if [ "$access" != local ]; then
      [ -n "$PUBLIC_IP" ] || find_addresses
      # The panel, the game servers and people outside all use the address the panel has.
      if [ "$AUTO_NODE" = 1 ]; then
        for h in "$PUBLIC_IP" "$LOCAL_IP"; do
          case "$h" in ''|127.*) continue ;; esac
          if on_this_machine "$h"; then addr="$h"; break; fi
        done
      fi
    fi
  fi

  if [ "$AUTO_NODE" = 1 ]; then
    # Docker rewrites the source of the panel's connections, to what depends on the
    # machine: see which it is. This account can do everything, so it gets "any
    # address" only when the firewall above lets nobody in from outside.
    while read -r h; do [ -z "$h" ] || hosts+=("$h"); done < <(seen_by_mariadb "$addr" "$port")
    if [ "$access" = local ] || [ "${#hosts[@]}" = 0 ]; then
      if [ "$closed" = 1 ] && [ "$access" != local ]; then hosts+=("$addr"); else hosts+=("%"); fi
    fi
  else
    hosts=("$PANEL_IP")
  fi
  old=""
  if [ -n "${RIBBON_SETUP_USER:-}" ] && [ "${RIBBON_SETUP_WORKING:-0}" = 0 ]; then user="$RIBBON_SETUP_USER"
  elif [ "$DATABASE_ONLY" = 1 ] && [ "$("$MYSQL_CLI" -uroot -N -B -e "SELECT COUNT(*) FROM mysql.user WHERE user = '$user'")" != 0 ]; then
    # Another panel may be using that one. And a host that works keeps its account
    # until the panel has the new one, so that a failure changes nothing.
    user="ribbon_host_$(rand 6 | tr 'A-Z' 'a-z')"
  fi
  [ "${RIBBON_SETUP_WORKING:-0}" = 0 ] || old="${RIBBON_SETUP_USER:-}"
  # Password rules on some servers want one of each kind of character.
  password="$(rand 28)-Aa1"
  for h in "${hosts[@]}"; do
    if [ "$("$MYSQL_CLI" -uroot -N -B -e "SELECT COUNT(*) FROM mysql.user WHERE user = '$user' AND host = '$h'")" = 0 ]; then DBHOST_USERS+=("'$user'@'$h'"); fi
    if ! "$MYSQL_CLI" -uroot <<SQL
CREATE USER IF NOT EXISTS '$user'@'$h' IDENTIFIED BY '$password';
ALTER USER '$user'@'$h' IDENTIFIED BY '$password';
GRANT ALL PRIVILEGES ON *.* TO '$user'@'$h' WITH GRANT OPTION;
FLUSH PRIVILEGES;
SQL
    then database_host_failed "MariaDB didn't let its root user create the account $user."; return 0; fi
  done
  if [ "$AUTO_NODE" = 1 ]; then
    args=()
    # Docker's network only exists once ribbon-wings has run.
    on_this_machine "$addr" || args+=(--no-test)
    [ -z "${RIBBON_SETUP_HOST_ID:-}" ] || args+=(--id "$RIBBON_SETUP_HOST_ID")
    if ! RIBBON_DATABASE_HOST_PASSWORD="$password" "${RIBBON_SETUP_BIN:-$BIN_DIR/ribbon}" --env "$ENV_FILE" database-host:make \
        --name "$(node_name)" --host "$addr" --port "$port" --username "$user" --node "${RIBBON_SETUP_NODE:-$NODE_FQDN}" "${args[@]}"; then
      database_host_failed "The panel couldn't use the new database host."; return 0
    fi
  fi
  DBHOST_PENDING=0

  [ -z "$old" ] || drop_accounts "$old"
  [ "$AUTO_NODE" = 0 ] || [ "$access" = local ] || [ "$access" = keep ] || drop_accounts "$user" "${hosts[@]}"
  if command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | has '^Status: active'; then
    for h in ribbon0 pterodactyl0; do ufw allow in on "$h" to any port "$port" proto tcp >/dev/null 2>&1 || true; done
    [ -z "$PANEL_IP" ] || ufw allow from "$PANEL_IP" to any port "$port" proto tcp >/dev/null 2>&1 || true
  fi
  if [ -n "$PANEL_IP" ] && systemctl is-active -q firewalld 2>/dev/null; then
    firewall-cmd -q --permanent --add-rich-rule="rule family=ipv4 source address=$PANEL_IP port port=$port protocol=tcp accept" || true
    firewall-cmd -q --reload || true
  fi
  [ "$now" = "$access" ] || other_firewall remove "$now" "$port"
  other_firewall add "$access" "$port"

  if [ "$AUTO_NODE" = 1 ]; then
    ok "Game servers can have databases (a server's Databases tab)"
    if [ "$closed" = 1 ]; then note "Database host" "$addr:$port, $(access_words "$access")"
    else note "Database host" "$addr:$port (MariaDB's own settings decide who else can connect)"; fi
  else
    note "Database host" "add it in Admin > Database hosts:"
    note "" "host $addr, port $port, user $user, password $password"
    [ "$closed" = 0 ] || note "" "port $port answers to $PANEL_IP and this machine's game servers, $(access_words "$access")"
  fi
  if [ "$closed" = 1 ] && [ "$access" != local ]; then
    [ -z "$PUBLIC_IP" ] || [ "$PUBLIC_IP" = "$addr" ] || note "From the internet" "$PUBLIC_IP:$port, once your router or provider sends that port here"
    note "Provider firewall" "if your provider has one, open port $port (TCP) there too"
  fi
  [ "$DATABASE_ONLY$AUTO_NODE" != 11 ] || note "To change who" "run this command again"
}

# ---- who may connect
# What it is now: like DB_ACCESS, or nothing when it isn't set up. The firewall file
# says so (one without that line is from before there was a choice).
database_access_now() {
  local now
  if [ -f "$DATABASE_NFT" ]; then
    now="$(sed -n 's/^# access: //p' "$DATABASE_NFT" | head -1)"
    echo "${now:-local}"
    return 0
  fi
  has_mariadb_server || return 0
  find_mysql_cli
  "$MYSQL_CLI" -uroot -e 'SELECT 1' >/dev/null 2>&1 || return 0
  [ "$(mariadb_listens)" = local ] || echo keep
}

access_words() { # access
  case "$1" in
    local) echo "closed to the internet" ;;
    public) echo "open to the internet" ;;
    keep) echo "open as it was before" ;;
    *) echo "open only to ${1//,/, }" ;;
  esac
}

# Only by itself and with someone there to answer: with options, or from a script, it goes on.
ask_database_access_once() {
  if [ -n "$DB_ACCESS" ] || [ "$DATABASE_ONLY" = 0 ] || [ "$ASSUME_YES" = 1 ] || ! has_tty; then return 0; fi
  if [ -n "${RIBBON_SETUP_BIN:-}" ] && [ "${RIBBON_SETUP_ASK:-0}" = 0 ]; then return 0; fi
  ask_database_access
}

ask_database_access() {
  local now is="" loses="" l s p
  now="$(database_access_now)"
  [ -z "$now" ] || is=" (as it is now)"
  [ "$now" != keep ] || loses=" What connects from outside now is cut off."
  l="local|Local: only the panel and the game servers on this machine. Port 3306 is closed to the internet, the safest."
  s="some|Some addresses: also the IPs you write, for example your website's server or your home."
  p="public|Public: anyone on the internet who has a username and password. Port 3306 is open to everyone, and bots will try passwords on it."
  case "$now" in
    keep) choose DB_ACCESS "Who may connect to the databases?" "keep|Leave it as it is: MariaDB here already accepts connections from outside." "$l$loses" "$s$loses" "$p" ;;
    public) choose DB_ACCESS "Who may connect to the databases?" "$p$is" "$l" "$s" ;;
    ''|local) choose DB_ACCESS "Who may connect to the databases?" "$l$is" "$s" "$p" ;;
    *) choose DB_ACCESS "Who may connect to the databases?" "$s Now: ${now//,/, }" "$l" "$p" ;;
  esac
  if [ "$DB_ACCESS" = some ]; then
    case "$now" in keep|public|local) now="" ;; esac
    ask DB_ACCESS "Their IP addresses, with commas between" "$now" check_addresses
    DB_ACCESS="$(one_per_line "$DB_ACCESS" | paste -sd,)"
  fi
}

one_per_line() { printf '%s\n' "$1" | tr ', ' '\n\n' | sed '/^$/d' | sort -u; }

check_addresses() {
  local a o; o="$(one_per_line "$1")"
  [ -n "$o" ] || { echo "Write at least one address, like 203.0.113.10."; return 0; }
  while read -r a; do
    if ! [[ "$a" =~ ^([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})(/([0-9]{1,2}))?$ ]] \
      || [ "${BASH_REMATCH[1]}" -gt 255 ] || [ "${BASH_REMATCH[2]}" -gt 255 ] || [ "${BASH_REMATCH[3]}" -gt 255 ] || [ "${BASH_REMATCH[4]}" -gt 255 ] \
      || [ "${BASH_REMATCH[6]:-32}" -gt 32 ] || [ "${BASH_REMATCH[6]:-32}" -lt 8 ]; then
      echo "$a isn't an IPv4 address like 203.0.113.10, or a range like 203.0.113.0/24."
      return 0
    fi
  done <<<"$o"
}

# From the option, before anything is done.
check_database_access() {
  local bad
  case "$DB_ACCESS" in ''|local|public|keep) return 0 ;; esac
  bad="$(check_addresses "$DB_ACCESS")"
  [ -z "$bad" ] || die "Who may connect is local, public or IP addresses: $bad"
  DB_ACCESS="$(one_per_line "$DB_ACCESS" | paste -sd,)"
}

drop_accounts() { # user, hosts to keep
  local user="$1" h; shift
  while read -r h; do
    [ -n "$h" ] || continue
    case " $* " in *" $h "*) continue ;; esac
    "$MYSQL_CLI" -uroot -e "DROP USER IF EXISTS '$user'@'$h'" >/dev/null 2>&1 || warn "Couldn't remove the old account $user@$h from MariaDB"
  done < <("$MYSQL_CLI" -uroot -N -B -e "SELECT host FROM mysql.user WHERE user = '$user'" 2>/dev/null || true)
}

# ufw and firewalld drop what Ribbon's own table lets through, so they get the same.
other_firewall() { # add|remove, access, port
  local rules=() rule a del=()
  case "$2" in ''|local|keep) return 0 ;; esac
  if command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | has '^Status: active'; then
    [ "$1" = add ] || del=(delete)
    if [ "$2" = public ]; then ufw "${del[@]}" allow "$3/tcp" >/dev/null 2>&1 || true
    else
      while read -r a; do ufw "${del[@]}" allow from "$a" to any port "$3" proto tcp >/dev/null 2>&1 </dev/null || true; done < <(one_per_line "$2")
    fi
  elif [ "$SKIP_SYSTEMD" = 0 ] && systemctl is-active -q firewalld 2>/dev/null; then
    if [ "$2" = public ]; then rules=("--$1-port=$3/tcp")
    else
      while read -r a; do rules+=("--$1-rich-rule=rule family=ipv4 source address=$a port port=$3 protocol=tcp accept"); done < <(one_per_line "$2")
    fi
    for rule in "${rules[@]}"; do
      firewall-cmd -q --permanent "$rule" 2>/dev/null || true
      firewall-cmd -q "$rule" 2>/dev/null || true
    done
  fi
}

on_this_machine() { ip -4 addr show 2>/dev/null | has -F " $1/"; }

# This machine's address as MariaDB sees it, in a connection from here to the given one.
seen_by_mariadb() { # address, port
  (
    exec 3<>"/dev/tcp/$1/$2" || exit 0
    ss -tnH "sport = :$2" 2>/dev/null | awk '{ print $4, $5 }' | tr -d '[]' | sed 's/::ffff://g' | while read -r to from; do
      [ "${to%:*}" = "$1" ] && on_this_machine "${from%:*}" && printf '%s\n' "${from%:*}"
    done | sort -u
  ) 2>/dev/null || true
}

database_host_failed() { # reason
  undo_database_host
  if [ "$DATABASE_ONLY" = 1 ]; then die "$1 Everything is back as it was."; fi
  warn "$1 There is no database host. Add one later: ribbon database-host:setup"
}

undo_database_host() {
  [ "$DBHOST_PENDING" = 1 ] || return 0
  DBHOST_PENDING=0
  local u
  for u in "${DBHOST_USERS[@]}"; do "$MYSQL_CLI" -uroot -e "DROP USER IF EXISTS $u" >/dev/null 2>&1 || true; done
  # First MariaDB, then the firewall that keeps it closed.
  unbind_mariadb
  [ "$FIREWALL_CHANGED" = 1 ] || return 0
  FIREWALL_CHANGED=0
  if [ -n "$FIREWALL_BEFORE" ]; then
    printf '%s\n' "$FIREWALL_BEFORE" >"$DATABASE_NFT"
    systemctl restart ribbon-mariadb-firewall.service || true
  else
    remove_database_firewall
  fi
}

remove_database_firewall() {
  systemctl disable --now ribbon-mariadb-firewall-check.timer >/dev/null 2>&1 || true
  systemctl disable --now ribbon-mariadb-firewall.service >/dev/null 2>&1 || true
  rm -f "$DATABASE_UNIT.service" "$DATABASE_UNIT-check.service" "$DATABASE_UNIT-check.timer" "$DATABASE_DROPIN" "$DATABASE_NFT"
  rmdir "$(dirname "$DATABASE_DROPIN")" 2>/dev/null || true
  systemctl daemon-reload || true
}

# --database-host by itself. `ribbon database-host:setup` runs this script with the
# RIBBON_SETUP_* variables, after it found this machine's node in the panel.
database_host_only() {
  if [ "${RIBBON_SETUP_REFRESH:-0}" = 1 ]; then refresh_database_firewall; return; fi
  local cli; cli="$(command -v ribbon || true)"
  if [ -n "${RIBBON_SETUP_BIN:-}" ]; then
    AUTO_NODE=1
  elif [ -z "$PANEL_IP" ]; then
    { [ -n "$cli" ] && [ -f "$ENV_FILE" ]; } || die "There's no Ribbon panel on this machine. Add --panel-ip with the address of the panel's machine: only it and this machine's game servers will reach MariaDB."
    local args=() in=/dev/null
    [ -z "$DB_ACCESS" ] || args=(--access "$DB_ACCESS")
    if [ "$ASSUME_YES" = 0 ] && has_tty; then in=/dev/tty; fi
    "$cli" --env "$ENV_FILE" database-host:setup "${args[@]}" <"$in"
    return
  fi
  setup_database_host
}

close_database_port() { # port, "ip,ip" of the panel when it's elsewhere, access
  [ "$SKIP_SYSTEMD" = 0 ] || return 1
  command -v nft >/dev/null 2>&1 || { pkg_refresh; pkg_install nftables; } || return 1
  local nft allowed a; nft="$(command -v nft)" || return 1
  mkdir -p /etc/ribbon
  FIREWALL_BEFORE="$(cat "$DATABASE_NFT" 2>/dev/null || true)"
  # Run again, a panel let in before stays. Older files only have it in the rule.
  allowed="$(sed -n 's/^# panel: //p' <<<"$FIREWALL_BEFORE")"
  if ! has '^# access: ' <<<"$FIREWALL_BEFORE"; then allowed="$(sed -n 's/.* ip saddr { \(.*\) } accept.*/\1/p' <<<"$FIREWALL_BEFORE")"; fi
  allowed="$(one_per_line "$2,$allowed" | paste -sd,)"
  FIREWALL_CHANGED=1
  {
    echo '# Ribbon installer: who may reach MariaDB on this machine. Change it with: ribbon database-host:setup'
    echo "# access: $3"
    [ -z "$allowed" ] || echo "# panel: $allowed"
    echo 'table inet ribbon_mariadb'
    echo 'delete table inet ribbon_mariadb'
    echo 'table inet ribbon_mariadb {'
    echo '  chain input {'
    echo '    type filter hook input priority -10; policy accept;'
    echo "    tcp dport $1 iifname { \"lo\", \"docker0\", \"ribbon0\", \"pterodactyl0\" } accept"
    echo "    tcp dport $1 iifname \"br-*\" accept"
    [ -z "$allowed" ] || echo "    tcp dport $1 ip saddr { ${allowed//,/, } } accept"
    case "$3" in
      public) ;;
      local) echo "    tcp dport $1 drop" ;;
      *)
        while read -r a; do echo "    tcp dport $1 ip saddr $a accept"; done < <(one_per_line "$3")
        echo "    tcp dport $1 drop" ;;
    esac
    echo '  }'
    echo '}'
  } >"$DATABASE_NFT"
  database_firewall_units "$nft"
  systemctl restart ribbon-mariadb-firewall.service
}

# The table has to outlive what other tools do: loading nftables.conf, for one,
# empties the whole ruleset first. So nftables.service loads it again right after,
# and a timer puts it back when something else removed it.
database_firewall_units() { # path of nft
  cat >"$DATABASE_UNIT.service" <<EOF2
[Unit]
Description=Who may reach MariaDB from outside (Ribbon)
After=nftables.service
Before=mariadb.service mysql.service mysqld.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=$1 -f $DATABASE_NFT
ExecStop=-$1 delete table inet ribbon_mariadb

[Install]
WantedBy=multi-user.target
EOF2
  mkdir -p "$(dirname "$DATABASE_DROPIN")"
  cat >"$DATABASE_DROPIN" <<EOF2
# Ribbon: who may reach MariaDB from outside
[Service]
ExecStartPost=-$1 -f $DATABASE_NFT
ExecReload=-$1 -f $DATABASE_NFT
EOF2
  cat >"$DATABASE_UNIT-check.service" <<EOF2
[Unit]
Description=Put back who may reach MariaDB from outside if it's gone (Ribbon)

[Service]
Type=oneshot
ExecStart=/bin/sh -c '[ ! -f $DATABASE_NFT ] || $1 list table inet ribbon_mariadb >/dev/null 2>&1 || { echo "the firewall table was gone, loading it again"; exec $1 -f $DATABASE_NFT; }'
SyslogLevel=warning
LogLevelMax=warning
EOF2
  cat >"$DATABASE_UNIT-check.timer" <<EOF2
[Unit]
Description=Keep an eye on who may reach MariaDB from outside (Ribbon)

[Timer]
OnCalendar=*:*:0/30
AccuracySec=5s

[Install]
WantedBy=timers.target
EOF2
  systemctl daemon-reload
  systemctl enable ribbon-mariadb-firewall.service >/dev/null 2>&1 || true
  systemctl enable --now ribbon-mariadb-firewall-check.timer >/dev/null 2>&1 || true
}

# For a database host from before the timer.
refresh_database_firewall() {
  [ "$SKIP_SYSTEMD" = 0 ] && [ -f "$DATABASE_NFT" ] && [ -f "$DATABASE_UNIT.service" ] && [ ! -f "$DATABASE_UNIT-check.timer" ] || return 0
  local nft; nft="$(command -v nft)" || return 0
  database_firewall_units "$nft"
  systemctl start ribbon-mariadb-firewall-check.service || true
  ok "The firewall rule for MariaDB now comes back by itself when something removes it"
}

# ---------------------------------------------------------------- cloudflare tunnel
install_cloudflared() {
  if command -v cloudflared >/dev/null 2>&1; then ok "cloudflared already installed"; return 0; fi
  log "Installing cloudflared"
  if [ "$PM" = apt ]; then
    mkdir -p /usr/share/keyrings
    if curl -fsSL https://pkg.cloudflare.com/cloudflare-main.gpg -o /usr/share/keyrings/cloudflare-main.gpg; then
      echo "deb [signed-by=/usr/share/keyrings/cloudflare-main.gpg] https://pkg.cloudflare.com/cloudflared any main" >/etc/apt/sources.list.d/cloudflared.list
      pkg_refresh_done=0; pkg_refresh
      pkg_install cloudflared 2>/dev/null || true
    fi
  else
    curl -fsSL https://pkg.cloudflare.com/cloudflared.repo -o /etc/yum.repos.d/cloudflared.repo && pkg_install cloudflared 2>/dev/null || true
  fi
  if ! command -v cloudflared >/dev/null 2>&1; then
    # Not packaged for this CPU or release: Cloudflare's own build.
    rm -f /etc/apt/sources.list.d/cloudflared.list /etc/yum.repos.d/cloudflared.repo
    local a
    case "$ARCH" in x86_64) a=amd64 ;; aarch64) a=arm64 ;; armv7) a=armhf ;; armv6) a=arm ;; i686) a=386 ;; *) a="" ;; esac
    [ -n "$a" ] || { warn "Cloudflare has no cloudflared for $ARCH"; return 1; }
    curl -fsSL --retry 3 "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-$a" -o "$BIN_DIR/cloudflared.tmp" \
      || { warn "Couldn't download cloudflared"; return 1; }
    chmod 0755 "$BIN_DIR/cloudflared.tmp" && mv "$BIN_DIR/cloudflared.tmp" "$BIN_DIR/cloudflared"
  fi
  ok "$(cloudflared --version 2>/dev/null | head -1)"
}

has_tunnel_service() { [ "$SKIP_SYSTEMD" = 0 ] && systemctl cat cloudflared.service >/dev/null 2>&1; }

# The token alone, from the token or the whole command the dashboard shows.
read_tunnel_token() {
  local t
  t="$(printf '%s' "$1" | grep -oE 'eyJ[A-Za-z0-9+/=_-]{40,}' | head -1 || true)"
  [ -n "$t" ] && printf '%s' "$t" | tr '_-' '/+' | base64 -d 2>/dev/null | has '"t"' && printf '%s' "$t"
}

# "hostname service" for everything the tunnel carries.
tunnel_routes() {
  if [ "$MODE_PANEL" = 1 ]; then printf '%s http://127.0.0.1:%s\n' "$DOMAIN" "${LISTEN##*:}"; fi
  if [ "$MODE_NODE" = 1 ] && [ -n "$NODE_DOMAIN" ]; then
    local np="${NODE_PORT:-}"
    [ -z "$np" ] && [ "$MODE_PANEL" = 0 ] && np="$PORT"
    printf '%s http://127.0.0.1:%s\n' "$NODE_DOMAIN" "${np:-8080}"
  fi
}

setup_tunnel() {
  [ -n "$CLOUDFLARE" ] || return 0
  if [ "$CLOUDFLARE" != existing ]; then
    if has_tunnel_service; then
      warn "cloudflared already runs a tunnel on this machine, and there can be only one: adding to that one."
      CLOUDFLARE="existing"
    elif ! install_cloudflared; then
      CLOUDFLARE="existing"
    fi
  fi
  case "$CLOUDFLARE" in
    dashboard) tunnel_dashboard ;;
    login) tunnel_login ;;
    existing) show_routes "Add these to your tunnel or proxy:" ;;
  esac
  local host service
  while read -r host service; do note "Tunnel" "$host -> $service"; done < <(tunnel_routes)
  check_routes
}

show_routes() { # title
  local host service
  say ""
  say "$1"
  while read -r host service; do
    say "    Hostname: $(bold "$host")"
    say "    Service:  $(bold "$service")"
    say ""
  done < <(tunnel_routes)
}

tunnel_dashboard() {
  local answer token
  token="$(read_tunnel_token "$TUNNEL_TOKEN" || true)"
  if [ -z "$token" ]; then
    [ -z "$TUNNEL_TOKEN" ] || warn "That doesn't look like a tunnel token."
    has_tty || die "--cloudflare dashboard needs --tunnel-token"
    say ""
    say "$(bold "Cloudflare, step 1 of 2: make the tunnel")"
    say "  1. Open  https://dash.cloudflare.com/?to=/:account/tunnels"
    say "     (dash.cloudflare.com, then Networking > Tunnels)"
    say "  2. Create a tunnel, give it any name (for example ribbon), then Create Tunnel."
    say "  3. Pick Linux. It shows a command with a long token that starts with eyJ."
    say "     Don't run it: copy it and paste it here. The whole command is fine."
    while [ -z "$token" ]; do
      ask answer "Paste it here" ""
      token="$(read_tunnel_token "$answer" || true)"
      [ -n "$token" ] || say "  That has no tunnel token in it. It's the long text that starts with eyJ."
    done
  fi
  if [ "$SKIP_SYSTEMD" = 1 ]; then
    warn "systemd not available: run the tunnel yourself with: cloudflared tunnel run --token <token>"
  else
    while true; do
      log "Starting the tunnel"
      cloudflared service install "$token" >/dev/null 2>&1 || true
      if has_tunnel_service && systemctl is-active -q cloudflared; then ok "The tunnel is running and starts on boot"; break; fi
      warn "The tunnel didn't connect. Usually the token is wrong or incomplete, or port 7844 out is blocked."
      warn "More: journalctl -u cloudflared -n 30"
      [ "$WIZARD" = 1 ] || break
      choose answer "What now?" "again|Paste the token again" "skip|Go on, I'll fix it later"
      [ "$answer" = again ] || break
      cloudflared service uninstall >/dev/null 2>&1 || true
      token=""
      while [ -z "$token" ]; do ask answer "Paste it here" ""; token="$(read_tunnel_token "$answer" || true)"; done
    done
  fi
  show_routes "$(bold "Cloudflare, step 2 of 2: tell the tunnel where to go")"
  say "  Back in the dashboard, press Continue, or open the tunnel. Then for each one above:"
  say "  Routes > Add route > Published application, fill in the hostname and the service"
  say "  URL exactly as shown, and save. The DNS record is made for you."
}

tunnel_login() {
  has_tty || die "--cloudflare login needs a terminal"
  local cert="${HOME:-/root}/.cloudflared/cert.pem" name id out host service answer
  if [ ! -s "$cert" ]; then
    say ""
    say "$(bold "Cloudflare: sign in")"
    say "  Open the link below in any browser, sign in and pick your domain."
    say "  This goes on by itself when you're done."
    say ""
    cloudflared tunnel login </dev/tty >/dev/tty 2>&1 || true
    [ -s "$cert" ] || { warn "The sign-in wasn't finished."; tunnel_fallback; return; }
  fi
  name="ribbon-$(node_name | tr ' ' '-')-$(rand 5)"
  mkdir -p /etc/cloudflared
  log "Creating the tunnel $name"
  if ! out="$(cloudflared tunnel create --credentials-file /etc/cloudflared/ribbon.json "$name" 2>&1)"; then
    warn "Cloudflare didn't create the tunnel: $(printf '%s' "$out" | tail -1)"
    tunnel_fallback; return
  fi
  chmod 0600 /etc/cloudflared/ribbon.json
  id="$(sed -n 's/.*"TunnelID":"\([^"]*\)".*/\1/p' /etc/cloudflared/ribbon.json)"
  {
    echo "# Written by the Ribbon installer."
    echo "tunnel: $id"
    echo "credentials-file: /etc/cloudflared/ribbon.json"
    echo "ingress:"
    while read -r host service; do printf '  - hostname: %s\n    service: %s\n' "$host" "$service"; done < <(tunnel_routes)
    echo "  - service: http_status:404"
  } >/etc/cloudflared/config.yml
  while read -r host service <&4; do
    if ! out="$(cloudflared tunnel route dns "$id" "$host" 2>&1 </dev/null)"; then
      if printf '%s' "$out" | has -i 'already exists'; then
        choose answer "$host already has a DNS record. Point it at this tunnel instead?" "yes|Yes, replace it" "no|No, leave it"
        if [ "$answer" = yes ]; then out="$(cloudflared tunnel route dns --overwrite-dns "$id" "$host" 2>&1 </dev/null)" || warn "$(printf '%s' "$out" | tail -1)"; fi
      else
        warn "No DNS record for $host: $(printf '%s' "$out" | tail -1)"
      fi
    fi
    # Signed in for another domain, cloudflared makes panel.example.com.other.com.
    if printf '%s' "$out" | has "$host\.[a-z]"; then
      warn "You signed in for another domain than $host's. Remove $cert, run this again and pick the right one."
    fi
  done 4< <(tunnel_routes)
  if [ "$SKIP_SYSTEMD" = 1 ]; then
    warn "systemd not available: run the tunnel yourself with: cloudflared tunnel run"
  else
    cloudflared --config /etc/cloudflared/config.yml service install >/dev/null 2>&1 || true
    svc_enable cloudflared
    systemctl is-active -q cloudflared && ok "The tunnel is running and starts on boot"
  fi
}

tunnel_fallback() {
  say "  Going on with the dashboard instead."
  CLOUDFLARE="dashboard"
  tunnel_dashboard
}

# What a hostname answers from the internet: ok, or what's wrong with it.
route_state() { # host
  local code out host="$1" args=(--doh-url https://1.1.1.1/dns-query)
  # Asking Cloudflare directly: the system would remember "no such name" for a while.
  if grep -qwF "$host" /etc/hosts; then args=(); fi
  out="$(curl -s -o /dev/null -D - "${args[@]}" --max-time 12 "https://$host/" 2>/dev/null)" || true
  code="$(printf '%s' "$out" | awk '/^HTTP/ { c = $2 } END { print c }')"
  if printf '%s' "$out" | has -i '^cf-mitigated'; then
    echo "Cloudflare shows a bot check. Turn off Bot Fight Mode for this domain, or the node can't talk to the panel."
    return
  fi
  case "$code" in
    '') echo "doesn't answer yet (no DNS record, or it was just made)" ;;
    530) echo "the tunnel isn't connected" ;;
    502|503|504)
      # The node only starts after this.
      if [ "$host" = "$NODE_DOMAIN" ] && [ "$NODE_UP" = 0 ]; then echo ok
      else echo "the tunnel works, but the service URL is wrong (Cloudflare error $code)"; fi ;;
    302|303) echo "answers with a sign-in page (Cloudflare Access?), which the node can't pass" ;;
    *)
      if [ "$host" = "$DOMAIN" ] && [ "$code" != 200 ]; then echo "answers, but not with the panel (HTTP $code)"; else echo ok; fi ;;
  esac
}

check_routes() {
  local host service state bad answer i
  [ "$WIZARD" = 1 ] || return 0
  if [ "$CLOUDFLARE" != login ]; then pause "Press Enter when you've added them, and I'll check"; fi
  while true; do
    log "Checking from the internet"
    bad=0
    while read -r host service <&4; do
      for i in 1 2 3 4 5; do
        state="$(route_state "$host")"
        [ "$state" = ok ] && break
        [ "$i" = 5 ] || sleep 4
      done
      if [ "$state" = ok ]; then ok "$host"; else warn "$host $state"; bad=1; fi
    done 4< <(tunnel_routes)
    [ "$bad" = 1 ] || return 0
    choose answer "What now?" "retry|Check again" "show|Show the hostnames and services again" "skip|Go on, I'll finish this later"
    case "$answer" in
      show) show_routes "In the tunnel:"; pause "Press Enter to check again" ;;
      skip) note "Not finished" "the tunnel's hostnames. The node connects by itself once they work."; return 0 ;;
    esac
  done
}

migrate_node() {
  [ -f /etc/pterodactyl/config.yml ] || die "No /etc/pterodactyl/config.yml: this machine doesn't look like a Wings node"
  log "Replacing Wings with ribbon-wings (same config and server files)"
  fetch_binary ribbon-wings
  if [ "$SKIP_SYSTEMD" = 0 ]; then
    systemctl disable --now wings >/dev/null 2>&1 && ok "Stopped wings.service" || true
  fi
  [ -f "$BIN_DIR/wings" ] && mv "$BIN_DIR/wings" "$BIN_DIR/wings.backup" && ok "Kept the old binary as $BIN_DIR/wings.backup"
  write_node_unit
  svc_enable ribbon-wings
  # Its own settings say where it answers and which certificate it uses.
  local cfg=/etc/pterodactyl/config.yml host port cert scheme=http
  host="$(sed -n '/^api:/,/^[a-z]/ s/^ *host: *//p' "$cfg" | tr -d "'\"" | head -1)"
  case "$host" in ""|0.0.0.0|::) host=127.0.0.1 ;; *:*) host="[$host]" ;; esac
  port="$(sed -n '/^api:/,/^[a-z]/ s/^ *port: *//p' "$cfg" | tr -d "'\"" | head -1)"
  if sed -n '/^api:/,/^[a-z]/p' "$cfg" | grep -A3 '^ *ssl:' | has 'enabled: true'; then
    scheme=https
    cert="$(sed -n '/^api:/,/^[a-z]/ s/^ *cert: *//p' "$cfg" | tr -d "'\"" | head -1)"
    case "$cert" in /etc/letsencrypt/*) restart_node_on_renewal; ok "ribbon-wings will load renewed certificates" ;; esac
    if [ -f "$cert" ] && command -v openssl >/dev/null 2>&1 && ! openssl x509 -checkend 1209600 -noout -in "$cert" >/dev/null 2>&1; then
      warn "The node's certificate ends on $(openssl x509 -enddate -noout -in "$cert" | cut -d= -f2). Renew it before then, or the panel and browsers lose the node: certbot renew"
    fi
  fi
  NODE_LISTEN="$scheme://$host:${port:-8080}"
  wait_for_node
  if [ "$NODE_UP" = 1 ] || [ "$SKIP_SYSTEMD" = 1 ]; then ok "The node uses your existing config. Game servers kept running in Docker during the swap."
  elif [ -f "$BIN_DIR/wings.backup" ]; then
    warn "To go back to Wings: systemctl disable --now ribbon-wings; mv $BIN_DIR/wings.backup $BIN_DIR/wings; systemctl enable --now wings"
  fi
}

update_installed() {
  local any=0 args=(--yes)
  [ "$VERSION" = latest ] || args+=(--version "$VERSION")
  if [ -x "$BIN_DIR/ribbon" ]; then any=1; RIBBON_UPDATE_REPO="$REPO" "$BIN_DIR/ribbon" --env "$ENV_FILE" update "${args[@]}"; fi
  if [ -x "$BIN_DIR/ribbon-wings" ]; then any=1; RIBBON_UPDATE_REPO="$REPO" "$BIN_DIR/ribbon-wings" update "${args[@]}"; fi
  refresh_database_firewall
  [ "$any" = 1 ] || die "Neither ribbon nor ribbon-wings is installed in $BIN_DIR"
}

# ---------------------------------------------------------------- firewall
# Opens what has to be reachable from outside in ufw or firewalld. Docker opens
# game ports by itself.
needed_ports() {
  local p=()
  if [ "$MODE_PANEL" = 1 ]; then
    if [ "$LAN" = 1 ]; then p+=("${LISTEN##*:}"); elif [ "$WEBSERVER" = nginx ]; then p+=(80 443); fi
  fi
  if [ "$MODE_NODE" = 1 ]; then
    if [ "$LOCAL_ONLY" = 0 ]; then
      p+=("${NODE_PORT:-8080}")
      [ "$MODE_PANEL" = 1 ] || p+=(80)
    fi
    p+=(2022)
  fi
  printf '%s\n' "${p[@]}"
}

active_firewall() {
  if command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | has '^Status: active'; then echo ufw
  elif [ "$SKIP_SYSTEMD" = 0 ] && systemctl is-active -q firewalld 2>/dev/null; then echo firewalld; fi
}

open_firewall() {
  [ "$OPEN_FIREWALL" = 1 ] || return 0
  local fw port; fw="$(active_firewall)"
  [ -n "$fw" ] || return 0
  while read -r port; do
    [[ "$port" =~ ^[0-9]+$ ]] || continue
    if [ "$fw" = ufw ]; then ufw allow "$port/tcp" >/dev/null || warn "Couldn't open port $port in ufw"
    else firewall-cmd -q --permanent --add-port="$port/tcp" || warn "Couldn't open port $port in firewalld"; fi
  done < <(needed_ports)
  [ "$fw" = ufw ] || firewall-cmd -q --reload || true
  ok "Opened ports $(needed_ports | paste -sd ' ') in $fw"
}

# ---------------------------------------------------------------- questions
# Everything goes through /dev/tty: with `curl ... | bash`, stdin is this script.
say()  { printf '%s\n' "$*" >/dev/tty; }
bold() { printf '\033[1m%s\033[0m' "$*"; }

read_tty() { # variable
  local line
  IFS= read -r line </dev/tty || die "Cancelled"
  line="${line#"${line%%[![:space:]]*}"}"; line="${line%"${line##*[![:space:]]}"}"
  printf -v "$1" '%s' "$line"
}

# ask VARIABLE "Question" "default" [check]: check is a function that prints what's
# wrong with "$1", if anything.
ask() {
  local _v _bad
  while true; do
    printf '  \033[1;36m?\033[0m %s%s: ' "$2" "${3:+ [$3]}" >/dev/tty
    read_tty _v
    [ -n "$_v" ] || _v="$3"
    _bad=""
    [ -z "${4:-}" ] || _bad="$("$4" "$_v")"
    [ -n "$_bad" ] || break
    say "    $_bad"
  done
  printf -v "$1" '%s' "$_v"
}

# choose VARIABLE "Question" "value|Label" ...: Enter picks the first.
choose() {
  local _out="$1" _i=0 _n _o; shift
  say ""
  say "  $(bold "$1")"; shift
  for _o in "$@"; do _i=$((_i + 1)); say "    $_i) ${_o#*|}"; done
  while true; do
    printf '  \033[1;36m?\033[0m Choice [1]: ' >/dev/tty
    read_tty _n
    [ -n "$_n" ] || _n=1
    if [[ "$_n" =~ ^[0-9]{1,2}$ ]] && [ "$((10#$_n))" -ge 1 ] && [ "$((10#$_n))" -le "$_i" ]; then break; fi
    say "    A number from 1 to $_i."
  done
  _o="${!_n}"
  printf -v "$_out" '%s' "${_o%%|*}"
}

pause() {
  printf '\n  \033[1;36m?\033[0m %s ' "$1" >/dev/tty
  local _x; read_tty _x
}

clean_domain() { printf '%s' "$1" | tr 'A-Z' 'a-z' | sed -E 's|^https?://||; s|[/:].*$||; s|\.$||'; }
check_domain() {
  local d; d="$(clean_domain "$1")"
  if [[ "$d" =~ ^[0-9.]+$ ]]; then echo "That's an IP address. A name like panel.example.com is needed here."
  elif ! [[ "$d" =~ ^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z][a-z0-9-]*[a-z0-9]$ ]]; then echo "Write a full name, like panel.example.com."; fi
}
check_node_domain() {
  check_domain "$1"
  if [ "$(clean_domain "$1")" = "$DOMAIN" ]; then echo "The node needs a name of its own, different from the panel's."; fi
}
check_email() { [[ "$1" =~ ^[^[:space:]@]+@[^[:space:]@]+\.[^[:space:]@]+$ ]] || echo "Write an email address, like you@example.com."; }
check_user() { [[ "$1" =~ ^[A-Za-z0-9]([A-Za-z0-9_.-]*[A-Za-z0-9])?$ ]] || echo "Letters, digits, and . _ - in between."; }
check_password() { [ -z "$1" ] || [ "${#1}" -ge 8 ] || echo "At least 8 characters, or leave it empty."; }
check_ip() { [[ "$1" =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]] || echo "Write an IPv4 address, like 203.0.113.10."; }
check_url() { [[ "$1" =~ ^https?://[^[:space:]/]+/?$ ]] || echo "Write the panel's address with https://, like https://panel.example.com."; }
check_node_id() { [[ "$1" =~ ^[0-9]+$ ]] || echo "The number in the node's address in the panel: /admin/nodes/1 is 1."; }
check_token() { [[ "$1" == ptla_* ]] || echo "It starts with ptla_."; }
check_ports() {
  local p a b total=0
  for p in ${1//,/ }; do
    if ! [[ "$p" =~ ^([0-9]{4,5})(-([0-9]{4,5}))?$ ]]; then echo "Write ports or ranges, like 25565-25600,27015."; return; fi
    a="${BASH_REMATCH[1]}"; b="${BASH_REMATCH[3]:-$a}"
    if [ "$a" -le 1024 ] || [ "$b" -gt 65535 ] || [ "$b" -lt "$a" ]; then echo "$p isn't a range between 1025 and 65535."; return; fi
    if [ $((b - a)) -ge 1000 ]; then echo "At most 1000 ports in one range."; return; fi
    total=$((total + b - a + 1))
  done
  [ "$total" -gt 0 ] || echo "At least one port is needed."
}

ask_domain() { ask "$1" "$2" "$3" "${4:-check_domain}"; printf -v "$1" '%s' "$(clean_domain "${!1}")"; }

# Tells when a name doesn't point here yet, which is what most often stops a certificate.
check_dns() { # domain
  local found answer
  [ -n "$PUBLIC_IP" ] || return 0
  while true; do
    found="$(getent ahostsv4 "$1" 2>/dev/null | awk '{ print $1 }' | sort -u | paste -sd ' ' || true)"
    case " $found " in *" $PUBLIC_IP "*) ok "$1 points to this machine"; return 0 ;; esac
    say ""
    if [ -z "$found" ]; then say "  $1 has no DNS record yet."
    else say "  $1 points to $found, not to this machine ($PUBLIC_IP)."; fi
    say "  Where your domain is managed, add an A record: $1 -> $PUBLIC_IP"
    say "  In Cloudflare set it to $(bold "DNS only") (grey cloud), or pick the tunnel instead."
    choose answer "What now?" "retry|Check again" "skip|Go on anyway"
    [ "$answer" = retry ] || return 0
  done
}

ask_cloudflare() {
  if has_tunnel_service; then
    say ""
    say "  cloudflared already runs a tunnel on this machine, so I'll use that one."
    CLOUDFLARE="existing"
    return
  fi
  choose CLOUDFLARE "How do you want to set up the tunnel?" \
    "dashboard|From the Cloudflare dashboard: I tell you what to click, you paste one command here (easiest to change later)" \
    "login|Automatic: you sign in with a link, I make the tunnel and the DNS records" \
    "existing|I already have a tunnel elsewhere: just tell me what to add"
}

wizard() {
  local what access answer items=() has_panel=0 has_node=0
  { [ -x "$BIN_DIR/ribbon" ] && [ -f "$ENV_FILE" ]; } && has_panel=1
  { [ -x "$BIN_DIR/ribbon-wings" ] && [ -f "$(node_config)" ]; } && has_node=1
  say ""
  say "  $(bold "Ribbon setup")"
  say "  A few questions, then everything is installed. Enter picks what's in [brackets],"
  say "  Ctrl+C stops. Nothing changes on this machine until you confirm."

  [ "$has_panel$has_node" = 00 ] || items+=("update|Update what's installed here to the newest release")
  if [ "$has_panel" = 0 ] && [ -f "$PTERO_DIR/.env" ]; then items+=("migrate-panel|Move the Pterodactyl panel on this machine to Ribbon (keeps everything)"); fi
  if [ "$has_node" = 0 ] && [ -f /etc/pterodactyl/config.yml ]; then items+=("migrate-node|Replace Wings on this machine with Ribbon Wings (servers keep running)"); fi
  items+=("both|Panel and node on this machine: everything you need to run game servers")
  items+=("panel|Only the panel: game servers run on other machines")
  items+=("node|Only a node: the panel is on another machine")
  choose what "What do you want to install?" "${items[@]}"
  case "$what" in
    update) MODE_UPDATE=1; return ;;
    migrate-panel) MIGRATE_PANEL=1 ;;
    migrate-node) MIGRATE_NODE=1 ;;
    both) MODE_PANEL=1; MODE_NODE=1 ;;
    panel) MODE_PANEL=1 ;;
    node) MODE_NODE=1 ;;
  esac
  find_addresses
  if [ "$MODE_PANEL" = 1 ]; then wizard_panel; elif [ "$MODE_NODE" = 1 ]; then wizard_node; fi
  if [ "$MODE_NODE" = 1 ]; then
    choose answer "Let users create MySQL databases for their game servers?" \
      "yes|Yes, set up MariaDB for that on this machine" "no|No (you can add one later)"
    if [ "$answer" = yes ]; then
      DATABASE_HOST=1
      ask_database_access
      if [ "$MODE_PANEL" = 0 ]; then ask PANEL_IP "IP address of the panel's machine (only it may connect from outside)" "" check_ip; fi
    fi
  fi
  finish_options

  say ""
  say "  $(bold "Ready to install")"
  if [ "$MODE_PANEL" = 1 ]; then
    say "    Panel          $(if [ "$LAN" = 1 ]; then echo "http://$DOMAIN:<port>"; elif [ "$SSL" = yes ] || [ "$LOCAL_ONLY" = 1 ]; then echo "https://$DOMAIN"; else echo "http://$DOMAIN"; fi)"
    say "    Admin          $ADMIN_USER ($ADMIN_EMAIL)"
  fi
  if [ "$AUTO_NODE" = 1 ]; then say "    Node           ${NODE_DOMAIN:-$DOMAIN}, game ports $GAME_PORTS"
  elif [ "$MODE_NODE" = 1 ]; then say "    Node           number $NODE_ID of $PANEL_URL"; fi
  [ "$DATABASE_HOST" = 0 ] || say "    Databases      MariaDB for game servers, $(access_words "$DB_ACCESS")"
  case "$CLOUDFLARE" in
    dashboard) say "    Cloudflare     tunnel from the dashboard" ;;
    login) say "    Cloudflare     tunnel made for you after you sign in" ;;
    existing) say "    Tunnel/proxy   yours" ;;
  esac
  [ "$MIGRATE_PANEL" = 0 ] || say "    Panel          moves from Pterodactyl, same database; its queue worker and cron job stop"
  [ "$MIGRATE_NODE" = 0 ] || say "    Node           Wings is replaced by Ribbon Wings"
  local fw; fw="$(active_firewall)"
  if [ -n "$fw" ] && [ "$MODE_PANEL$MODE_NODE" != 00 ] && [ -n "$(needed_ports)" ]; then
    OPEN_FIREWALL=1
    say "    Firewall       opens ports $(needed_ports | grep -v auto | paste -sd ' ') in $fw"
  fi
  choose answer "Start?" "yes|Yes, install" "no|No, stop here"
  [ "$answer" = yes ] || { say "  Nothing was changed."; exit 0; }
  ASSUME_YES=1
}

wizard_panel() {
  local access both=0
  [ "$MODE_NODE" = 0 ] || both=1
  choose access "How will people open the panel?" \
    "domain|With my domain, straight to this machine: free HTTPS certificate, needs ports 80 and 443 open" \
    "cloudflare|Through Cloudflare Tunnel: no open ports for the panel, hides this machine's IP" \
    "lan|Only on my network, without a domain: for home or a test" \
    "proxy|Through a reverse proxy I already run on this machine"
  case "$access" in
    domain)
      ask_domain DOMAIN "The panel's domain (for example panel.example.com)" "" check_domain
      check_dns "$DOMAIN"
      ask EMAIL "Your email (for the certificate and the admin account)" "" check_email
      # The node answers on the same name, on its own port.
      ;;
    cloudflare|proxy)
      LOCAL_ONLY=1
      [ "$access" = proxy ] || say ""
      [ "$access" = proxy ] || say "  Your domain has to be on Cloudflare already."
      ask_domain DOMAIN "The panel's hostname (for example panel.example.com)" "" check_domain
      if [ "$both" = 1 ]; then
        say "  The node needs a second hostname: browsers talk to it for the console and files."
        ask_domain NODE_DOMAIN "The node's hostname" "node.${DOMAIN#*.}" check_node_domain
        say "  Game ports and SFTP (2022) don't go through it: players connect to ${PUBLIC_IP:-this machine} directly."
      fi
      if [ "$access" = cloudflare ]; then ask_cloudflare; else CLOUDFLARE="existing"; fi
      ask ADMIN_EMAIL "Your email (for the admin account)" "" check_email
      ;;
    lan)
      LAN=1
      ask DOMAIN "This machine's address on your network" "$LOCAL_IP" check_ip
      ask ADMIN_EMAIL "Your email (for the admin account)" "admin@example.com" check_email
      ;;
  esac
  ADMIN_GIVEN=1
  ask ADMIN_USER "Admin username" "$ADMIN_USER" check_user
  ask ADMIN_PASSWORD "Admin password (leave empty to get a strong one)" "" check_password
  if [ "$both" = 1 ]; then ask GAME_PORTS "Ports for game servers" "$GAME_PORTS" check_ports; GAME_PORTS="${GAME_PORTS// /}"; fi
}

wizard_node() {
  local config
  say ""
  say "  In the panel: Admin > Nodes, create the node if you haven't, open it and go to"
  say "  Configuration. Its install command has the three things asked here."
  while true; do
    ask PANEL_URL "The panel's address" "$PANEL_URL" check_url
    PANEL_URL="${PANEL_URL%/}"
    ask NODE_ID "The node's number (--node-id)" "$NODE_ID" check_node_id
    ask TOKEN "The token (--token, starts with ptla_)" "$TOKEN" check_token
    if config="$(curl -fsS --max-time 20 -H "Authorization: Bearer $TOKEN" -H 'Accept: application/json' "$PANEL_URL/api/application/nodes/$NODE_ID/configuration" 2>&1)" \
      && [[ "$config" == *'"token_id"'* ]]; then
      ok "The panel knows this node"
      break
    fi
    case "$config" in
      *401*|*403*) say "    The panel refused the token (or Cloudflare blocked this machine)." ;;
      *404*) say "    The panel has no node with number $NODE_ID." ;;
      *) say "    The panel didn't answer as expected: $(printf '%s' "$config" | head -1 | cut -c1-160)" ;;
    esac
  done
  # A node with the tunnel option listens on 127.0.0.1 only.
  if [[ "$config" =~ \"host\":\"127\.0\.0\.1\",\"port\":([0-9]+) ]]; then
    LOCAL_ONLY=1; NODE_PORT="${BASH_REMATCH[1]}"
    say ""
    say "  This node is set to run behind a tunnel or proxy."
    ask_domain NODE_DOMAIN "The node's hostname, as it is in the panel" "" check_domain
    ask_cloudflare
  else
    if [[ "$config" =~ \"port\":([0-9]+) ]]; then NODE_PORT="${BASH_REMATCH[1]}"; fi
    if [[ "$config" =~ \"enabled\":true,\"cert\":\"/etc/letsencrypt/live/([^/]+)/ ]]; then
      # Without the proxy's certificate, ribbon-wings needs its own.
      local fqdn="${BASH_REMATCH[1]}"
      if ! has_certificate "$fqdn"; then
        check_dns "$fqdn"
        ask EMAIL "Your email (for the node's HTTPS certificate)" "" check_email
      fi
    fi
  fi
}

# ---------------------------------------------------------------- main
# Also when a step fails: by then there may be a panel, with a password made here.
print_summary() {
  local code=$? title="Ribbon is installed"
  undo_database_host
  [ "${#SUMMARY[@]}" -gt 0 ] || return 0
  if [ "$DATABASE_ONLY" = 1 ]; then title="MariaDB is ready for game servers"
  elif [ "$code" != 0 ]; then title="The installation stopped before the end. What's there so far:"
  elif [ -n "$NODE_LISTEN" ] && [ "$NODE_UP" = 0 ] && [ "$SKIP_SYSTEMD" = 0 ]; then title="Ribbon is installed, but the node isn't running yet"; fi
  printf '\n\033[1m%s\033[0m\n\n' "$title"
  printf '  %s\n' "${SUMMARY[@]}"
  printf '\n'
}

main() {
  trap print_summary EXIT
  command -v curl >/dev/null 2>&1 || { pkg_refresh; pkg_install curl; }
  check_database_access
  if [ "$DATABASE_ONLY" = 1 ]; then database_host_only; return; fi
  if [ "$WIZARD" = 1 ]; then wizard; else finish_options; fi
  if [ "$MODE_UPDATE" = 1 ]; then update_installed; return; fi
  [ "$MIGRATE_PANEL" = 0 ] || migrate_panel
  [ "$MODE_PANEL" = 0 ] || install_panel
  open_firewall
  if [ "$MODE_PANEL$MODE_NODE" != 00 ]; then setup_tunnel; fi
  [ "$MIGRATE_NODE" = 0 ] || migrate_node
  [ "$MODE_NODE" = 0 ] || install_node
  [ "$DATABASE_HOST" = 0 ] || setup_database_host
  if [ "$MODE_NODE" = 1 ]; then note "SFTP" "port 2022, open it in your provider's firewall together with the game ports"; fi
}

main; exit 0
