#!/usr/bin/env bash
# Ribbon installer: panel, node (ribbon-wings), or both, on Debian, Ubuntu,
# Fedora, Rocky/Alma/RHEL. Can also take over an existing Pterodactyl panel
# or replace Wings on an existing node, keeping all data.
#
#   Run as root. Not root? Use `sudo bash` in place of `bash`.
#   curl -sSL https://github.com/rexsystems/ribbon/releases/latest/download/install.sh | bash -s -- --panel --domain panel.example.com --email you@example.com
#   bash install.sh --panel --local-only --domain panel.example.com   # behind Cloudflare Tunnel: 127.0.0.1 + free port, no nginx
#   bash install.sh --node --panel-url https://panel.example.com --token ptla_xxx --node-id 1
#   bash install.sh --migrate-panel            # existing Pterodactyl in /var/www/pterodactyl
#   bash install.sh --migrate-node             # replace Wings, same /etc/pterodactyl/config.yml and server files
#   bash install.sh --update                   # update ribbon / ribbon-wings to the newest release
#
# Run with --help for every option.
set -euo pipefail

VERSION="${RIBBON_VERSION:-latest}"
REPO="${RIBBON_REPO:-rexsystems/ribbon}"
BIN_DIR="/usr/local/bin"
ENV_FILE="/etc/ribbon/.env"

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
ADMIN_USER="admin"
ADMIN_EMAIL=""
ADMIN_PASSWORD=""
DB_NAME="panel"
DB_USER="ribbon"
DB_PASSWORD=""
PANEL_URL=""
TOKEN=""
NODE_ID=""
FROM_SOURCE=0
LOCAL_BIN=""          # directory that already holds ribbon / ribbon-wings binaries
PTERO_DIR="/var/www/pterodactyl"
ASSUME_YES=0
SKIP_SYSTEMD=0

log()  { printf '\033[1;33m==>\033[0m %s\n' "$*"; }
ok()   { printf '\033[1;32m ok\033[0m %s\n' "$*"; }
warn() { printf '\033[1;31m !!\033[0m %s\n' "$*" >&2; }
die()  { warn "$*"; exit 1; }

usage() {
  cat <<'EOF'
Ribbon installer

What to install (pick one or more):
  --panel                 Install the Ribbon panel (MariaDB, nginx, TLS, systemd).
  --node                  Install ribbon-wings (Docker, systemd) on this machine.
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
  --panel-url URL         Panel URL, to fetch this node's configuration automatically.
  --token KEY             Application API key (ptla_...) with node read access.
  --node-id ID            Node id on the panel.

Other:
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
    --port) PORT="$2"; shift ;;
    --node-port) NODE_PORT="$2"; shift ;;
    --domain) DOMAIN="$2"; shift ;;
    --email) EMAIL="$2"; shift ;;
    --ssl) SSL="$2"; shift ;;
    --webserver) WEBSERVER="$2"; shift ;;
    --listen) LISTEN="$2"; shift ;;
    --admin-user) ADMIN_USER="$2"; shift ;;
    --admin-email) ADMIN_EMAIL="$2"; shift ;;
    --admin-password) ADMIN_PASSWORD="$2"; shift ;;
    --db-name) DB_NAME="$2"; shift ;;
    --db-user) DB_USER="$2"; shift ;;
    --db-password) DB_PASSWORD="$2"; shift ;;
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

[ "$MODE_PANEL$MODE_NODE$MIGRATE_PANEL$MIGRATE_NODE$MODE_UPDATE" = "00000" ] && { usage; exit 1; }
[ "$(id -u)" -eq 0 ] || die "Run this as root (or put sudo in front of bash if you have it)."
if [ "$LOCAL_ONLY" = 1 ]; then
  WEBSERVER="none"
  SSL="no"
  if [ -n "$PORT" ]; then
    case "$PORT" in ''|*[!0-9]*) die "--port must be a number" ;; esac
    LISTEN="127.0.0.1:$PORT"
  else
    LISTEN="127.0.0.1:auto"
  fi
fi
[ "$MODE_PANEL" = 1 ] && [ -z "$DOMAIN" ] && [ "$LOCAL_ONLY" = 0 ] && die "--panel needs --domain (or --local-only)"
[ -z "$ADMIN_EMAIL" ] && ADMIN_EMAIL="${EMAIL:-admin@${DOMAIN:-localhost}}"
if [ "$SSL" = "auto" ]; then
  if [ -n "$EMAIL" ] && [ "$WEBSERVER" = "nginx" ]; then SSL="yes"; else SSL="no"; fi
fi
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
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "$@" >/dev/null
  else
    dnf install -y -q "$@" >/dev/null
  fi
}
pkg_refresh_done=0
pkg_refresh() {
  [ "$pkg_refresh_done" = 1 ] && return
  if [ "$PM" = apt ]; then apt-get update -qq >/dev/null; fi
  pkg_refresh_done=1
}

rand() { local s; s=$(LC_ALL=C tr -dc 'A-Za-z0-9' </dev/urandom 2>/dev/null | head -c "${1:-32}" || true); printf '%s' "$s"; }

svc_enable() { # name
  if [ "$SKIP_SYSTEMD" = 1 ]; then warn "systemd not available: start $1 yourself"; return; fi
  systemctl daemon-reload
  systemctl enable --now "$1" >/dev/null 2>&1 || systemctl restart "$1"
}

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
install_mariadb() {
  if command -v mariadb >/dev/null 2>&1 || command -v mysql >/dev/null 2>&1; then
    ok "MySQL/MariaDB already installed"
  else
    log "Installing MariaDB"
    pkg_refresh
    pkg_install mariadb-server
  fi
  if [ "$SKIP_SYSTEMD" = 1 ]; then
    if ! mariadb-admin ping >/dev/null 2>&1 && ! mysqladmin ping >/dev/null 2>&1; then
      if command -v mariadbd-safe >/dev/null 2>&1; then (mariadbd-safe >/dev/null 2>&1 &); else (mysqld_safe >/dev/null 2>&1 &); fi
      sleep 5
    fi
  else
    systemctl enable --now mariadb >/dev/null 2>&1 || systemctl enable --now mysql >/dev/null 2>&1 || systemctl enable --now mysqld >/dev/null 2>&1 || true
  fi
  # MariaDB 11 (Debian 13 and newer) ships only `mariadb`, without the old
  # `mysql` name.
  if command -v mariadb >/dev/null 2>&1; then MYSQL_CLI="mariadb"; else MYSQL_CLI="mysql"; fi
  for _ in $(seq 1 30); do
    "$MYSQL_CLI" -uroot -e 'SELECT 1' >/dev/null 2>&1 && return
    sleep 1
  done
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

setup_nginx() {
  [ "$WEBSERVER" = nginx ] || return 0
  log "Setting up nginx for $DOMAIN"
  pkg_refresh
  command -v nginx >/dev/null 2>&1 || pkg_install nginx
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
  if [ "$SSL" = yes ]; then
    log "Requesting a Let's Encrypt certificate"
    if [ "$PM" = apt ]; then pkg_install certbot python3-certbot-nginx; else pkg_install certbot python3-certbot-nginx || pkg_install certbot; fi
    certbot --nginx --non-interactive --agree-tos --redirect -m "$EMAIL" -d "$DOMAIN" \
      || warn "certbot failed (DNS not pointing here yet?). Run: certbot --nginx -d $DOMAIN"
  fi
}

install_panel() {
  local scheme="http" url
  [ "$SSL" = yes ] && scheme="https"
  install_mariadb
  create_database
  fetch_binary ribbon
  mkdir -p /etc/ribbon
  # Behind a tunnel the public address is the tunnel's hostname, served over HTTPS.
  if [ -n "$DOMAIN" ]; then
    url="$scheme://$DOMAIN"
    [ "$LOCAL_ONLY" = 1 ] && url="https://$DOMAIN"
  else
    url="http://127.0.0.1"
  fi
  "$BIN_DIR/ribbon" setup --path "$ENV_FILE" --url "$url" --listen "$LISTEN" \
    --db-host 127.0.0.1 --db-name "$DB_NAME" --db-user "$DB_USER" --db-password "$DB_PASSWORD" >/dev/null
  # setup turns "auto" into a free port; read back what it picked.
  LISTEN="$(sed -n 's/^RIBBON_LISTEN=//p' "$ENV_FILE" | tr -d '"' | tail -1)"
  if [ -z "$DOMAIN" ]; then
    url="http://$LISTEN"
    "$BIN_DIR/ribbon" --env "$ENV_FILE" env:set APP_URL "$url" >/dev/null
  fi
  # Trust the local reverse proxy for the client IP.
  grep -q '^TRUSTED_PROXIES=' "$ENV_FILE" || echo 'TRUSTED_PROXIES=127.0.0.1' >>"$ENV_FILE"
  "$BIN_DIR/ribbon" --env "$ENV_FILE" migrate
  [ -z "$ADMIN_PASSWORD" ] && ADMIN_PASSWORD="$(rand 20)"
  "$BIN_DIR/ribbon" --env "$ENV_FILE" user:make --email "$ADMIN_EMAIL" --username "$ADMIN_USER" \
    --password "$ADMIN_PASSWORD" --admin >/dev/null 2>&1 || warn "Admin user not created (it may already exist)"
  write_panel_unit
  svc_enable ribbon
  setup_nginx
  if [ "$LOCAL_ONLY" = 1 ]; then
    ok "Panel running on http://$LISTEN (only reachable from this machine)"
    printf '\n  Point your tunnel at:  http://%s\n' "$LISTEN"
    printf '  Cloudflare Tunnel:     cloudflared tunnel --url http://%s  (or set it as the service of a public hostname)\n' "$LISTEN"
    [ -n "$DOMAIN" ] && printf '  Public address:        %s\n' "$url"
    printf '  Change it later:       ribbon listen --local [--port N] [--url https://panel.example.com]\n'
  else
    ok "Panel ready at $url"
  fi
  printf '\n  Admin login:  %s / %s\n  Config file:  %s\n  Updates:      ribbon update, as root (or Admin > Updates)\n\n' "$ADMIN_USER" "$ADMIN_PASSWORD" "$ENV_FILE"
}

# ---------------------------------------------------------------- migration
migrate_panel() {
  [ -f "$PTERO_DIR/.env" ] || die "No Pterodactyl install at $PTERO_DIR (use --pterodactyl-dir)"
  log "Taking over the Pterodactyl panel in $PTERO_DIR"
  if [ "$ASSUME_YES" != 1 ] && [ -t 0 ]; then
    read -r -p "Ribbon will use the same database and stop Pterodactyl's queue worker and cron job. Continue? [y/N] " a
    [[ "$a" =~ ^[Yy] ]] || die "Cancelled"
  fi
  fetch_binary ribbon
  mkdir -p /etc/ribbon
  "$BIN_DIR/ribbon" import-pterodactyl --from "$PTERO_DIR" --to "$ENV_FILE" --listen "$LISTEN"
  LISTEN="$(sed -n 's/^RIBBON_LISTEN=//p' "$ENV_FILE" | tr -d '"' | tail -1)"
  # Check the schema and connection before touching anything else.
  "$BIN_DIR/ribbon" --env "$ENV_FILE" migrate --no-seed
  # Ribbon runs schedules itself: stop Pterodactyl's worker and cron so nothing runs twice.
  if [ "$SKIP_SYSTEMD" = 0 ]; then
    systemctl disable --now pteroq >/dev/null 2>&1 && ok "Stopped pteroq.service" || true
  fi
  if crontab -l 2>/dev/null | grep -q 'artisan schedule:run'; then
    crontab -l | sed 's|^\([^#].*artisan schedule:run.*\)$|# disabled by ribbon: \1|' | crontab -
    ok "Commented out Pterodactyl's schedule:run cron job"
  fi
  write_panel_unit
  svc_enable ribbon
  # Point the existing nginx site at Ribbon, keeping a backup.
  local site=""
  for f in /etc/nginx/sites-available/pterodactyl.conf /etc/nginx/conf.d/pterodactyl.conf; do [ -f "$f" ] && site="$f"; done
  if [ -n "$site" ]; then
    cp "$site" "$site.pterodactyl-backup"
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
      || { cp "$site.pterodactyl-backup" "$site"; warn "nginx rejected the new config, restored the original. Point it at http://$LISTEN yourself."; }
  else
    warn "No Pterodactyl nginx site found. Point your web server at http://$LISTEN"
  fi
  ok "Done. Your users, servers, API keys and nodes keep working. Pterodactyl's files are untouched in $PTERO_DIR."
}

# ---------------------------------------------------------------- node
install_docker() {
  if command -v docker >/dev/null 2>&1; then
    # podman-docker installs a `docker` command that is Podman, which the daemon can't use.
    if docker --version 2>/dev/null | grep -qi podman; then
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
  else pkg_install moby-engine 2>/dev/null || curl -fsSL https://get.docker.com | sh >/dev/null; fi
  [ "$SKIP_SYSTEMD" = 1 ] || systemctl enable --now docker >/dev/null 2>&1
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

install_node() {
  install_docker
  fetch_binary ribbon-wings
  local cfg; cfg="$(node_config)"
  mkdir -p "$(dirname "$cfg")" /var/run/wings
  if [ -n "$PANEL_URL" ] && [ -n "$TOKEN" ] && [ -n "$NODE_ID" ]; then
    local listen_args=()
    if [ "$LOCAL_ONLY" = 1 ]; then
      local np="${NODE_PORT:-}"
      [ -z "$np" ] && [ "$MODE_PANEL" = 0 ] && np="$PORT"
      [ -z "$np" ] && np=8080
      case "$np" in *[!0-9]*) die "--node-port must be a number" ;; esac
      listen_args=(--listen "127.0.0.1:$np")
    fi
    "$BIN_DIR/ribbon-wings" configure --panel-url "$PANEL_URL" --token "$TOKEN" --node "$NODE_ID" --override "${listen_args[@]}"
    ok "Fetched this node's configuration from $PANEL_URL"
    if [ "$LOCAL_ONLY" = 1 ]; then
      ok "ribbon-wings listens on http://127.0.0.1:$np (only reachable from this machine)"
      printf '\n  Point a second tunnel hostname (e.g. node.example.com) at:  http://127.0.0.1:%s\n' "$np"
      printf '  In the panel (node > Settings), set that FQDN and turn on "Cloudflare Tunnel, or a proxy on the node itself".\n'
      printf '  Keep the SFTP port (2022) and your game ports open: they do not go through the tunnel.\n\n'
    fi
  elif [ -f "$cfg" ]; then
    ok "Keeping the existing $cfg"
  else
    warn "No $cfg yet. Copy it from the panel (Admin > Nodes > Configuration) or rerun with --panel-url, --token and --node-id."
  fi
  write_node_unit
  [ -f "$(node_config)" ] && svc_enable ribbon-wings
  ok "Node installed"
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
  ok "ribbon-wings is running with your existing config. Servers keep running in Docker during the swap."
}

update_installed() {
  local any=0 args=(--yes)
  [ "$VERSION" = latest ] || args+=(--version "$VERSION")
  if [ -x "$BIN_DIR/ribbon" ]; then any=1; RIBBON_UPDATE_REPO="$REPO" "$BIN_DIR/ribbon" --env "$ENV_FILE" update "${args[@]}"; fi
  if [ -x "$BIN_DIR/ribbon-wings" ]; then any=1; RIBBON_UPDATE_REPO="$REPO" "$BIN_DIR/ribbon-wings" update "${args[@]}"; fi
  [ "$any" = 1 ] || die "Neither ribbon nor ribbon-wings is installed in $BIN_DIR"
}

# ---------------------------------------------------------------- main
command -v curl >/dev/null 2>&1 || { pkg_refresh; pkg_install curl; }
if [ "$MODE_UPDATE" = 1 ]; then update_installed; exit 0; fi
[ "$MIGRATE_PANEL" = 1 ] && migrate_panel
[ "$MODE_PANEL" = 1 ] && install_panel
[ "$MIGRATE_NODE" = 1 ] && migrate_node
[ "$MODE_NODE" = 1 ] && install_node
exit 0
