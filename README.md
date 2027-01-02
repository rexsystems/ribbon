# Ribbon

Ribbon is a game server panel written in Rust: **Ribbon Panel** (`ribbon`) and
the node daemon **Ribbon Wings** (`ribbon-wings`). It does everything
Pterodactyl does, speaks the same APIs, uses the same database and runs the
same eggs, so an existing Pterodactyl install switches over in place.

- **Fast and small.** One binary per role (18 MB for the panel, 14 MB for the node), no PHP, no Redis, no queue
  worker. The panel serves 8 to 16 times more API requests per second than a
  tuned Pterodactyl and uses about 18 MB of memory (see
  [docs/BENCHMARKS.md](docs/BENCHMARKS.md)).
- **Same API.** The Application API, Client API and the node (remote) API match
  Pterodactyl 1.x route for route and field for field. Existing API keys, bots,
  billing modules and scripts keep working.
- **Same data.** Ribbon reads Pterodactyl's MySQL/MariaDB schema and its
  `APP_KEY` encryption as they are: users, passwords, 2FA, API keys, servers,
  nodes, eggs, schedules, backups and activity carry over untouched.
- **Same nodes.** Ribbon Wings reads `/etc/pterodactyl/config.yml` and serves
  the Wings protocol, so it replaces Wings on a node without touching server
  files. The panel also drives stock Wings nodes, and stock Pterodactyl can
  drive Ribbon Wings.
- **Same eggs.** PTDL_v1 and PTDL_v2 egg files import and export unchanged.

## Features

Everything in Pterodactyl 1.x: users and subusers with fine-grained
permissions, 2FA with recovery codes, account and application API keys, SSH
keys for SFTP, locations, multiple nodes with allocations, server creation with
egg variables and auto-deployment, build/startup changes, suspension,
reinstall, transfers between nodes, nests and eggs (import/export, inheritance),
database hosts and per-server databases, mounts, the console over websockets,
the file manager (edit, upload, download, archive, pull from URL), SFTP, local
and S3 backups with restore, schedules with tasks, activity logs, password
reset mail, reCAPTCHA and the admin area.

On top of that: a library of about 200 eggs (Minecraft, languages, Discord bots,
databases, self-hosted apps, Steam and other games) that a new panel starts with
and an existing one can pick from in Admin > Nests > Egg library; a full file
editor; a trash that keeps deleted files for 7 days, search in names and text,
folder upload and pictures; a console with search and a log download; progress for
backups, restores, archives, downloads, copies and transfers; a server list in your
own order and groups; and a theme studio with
presets, colors, five navigation styles, four looks for the server list,
backgrounds, icon sets, branding, the sign-in page, announcements and custom CSS.

Optional extensions for Minecraft servers, all off until you turn them on in
Admin > Extensions: a plugin and mod installer and a modpack installer (from
[Fetch](https://fetch.rexsystems.me), and Modrinth if you want it), a version
changer (Paper, Purpur, Folia, Fabric and Vanilla, and Velocity, BungeeCord and
Lilac for proxies), a form for `server.properties` and a player manager.

An AI assistant, also off by default (Admin > Extensions): ask why a server
crashed, have it change a config or install a plugin. When a server crashes or
prints an error, the panel says so on every page, with a button that has the
assistant find out why and fix it. It works through the
panel's own API as the person asking, so it can't do more than they can, and each
chat has a level: look only, ask before changes, ask before risky ones, or full
access. An admin sets the highest level, what it may touch, and who may use it.
It runs on an API key (Claude, OpenAI, Gemini, OpenRouter, Mistral, DeepSeek,
Groq, xAI, or your own Ollama), shared by an admin or a person's own, or on a
ChatGPT plan. Claude Code, Codex and other apps can use the same tools over MCP
at `/mcp`, which is how to use a Claude plan with it.

## Install

On a clean Debian, Ubuntu, Fedora, Rocky, Alma or RHEL server, as root (with sudo,
write `sudo bash` in place of `bash`):

```sh
curl -sSL https://github.com/rexsystems/ribbon/releases/latest/download/install.sh | bash
```

It asks what you want, shows what it's going to do, then does it:

- **What**: the panel and a node on the same machine, only the panel, or only a
  node. With both, the node is added to the panel, gets its game ports and starts.
- **How people reach it**: your domain with a free HTTPS certificate, Cloudflare
  Tunnel, only your own network (no domain), or a reverse proxy you already run.
- **Which kind of tunnel**: from the Cloudflare dashboard (it says what to click,
  you paste one command), or automatic (you sign in with a link and it makes the
  tunnel and the DNS records). Either way it checks that both hostnames work.
- **Databases for game servers**: MariaDB set up as a database host, with port 3306
  closed to everyone but the panel and the game servers on that machine, or
  open to the addresses you write, or to everyone.

Running it again is safe: it updates the address and keeps your data.

### Without questions

Everything on one machine:

```sh
curl -sSL https://github.com/rexsystems/ribbon/releases/latest/download/install.sh \
  | bash -s -- --panel --node --database-host --domain panel.example.com --email you@example.com
```

Only the panel (MariaDB, nginx and a Let's Encrypt certificate): leave out `--node
--database-host`. On your own network, without a domain: `--lan` in place of
`--domain` and `--email`.

A node on another machine (the panel shows this command, filled in, on the node's
Configuration tab):

```sh
curl -sSL https://github.com/rexsystems/ribbon/releases/latest/download/install.sh \
  | bash -s -- --node --panel-url https://panel.example.com --token ptla_... --node-id 1
```

Behind Cloudflare Tunnel (no nginx, no certificate, everything listens on
`127.0.0.1`), with a tunnel made in the dashboard. Point the panel's hostname at
`http://127.0.0.1:8100` and the node's at `http://127.0.0.1:8080`:

```sh
curl -sSL https://github.com/rexsystems/ribbon/releases/latest/download/install.sh \
  | bash -s -- --panel --node --local-only --domain panel.example.com \
      --node-domain node.example.com --tunnel-token eyJ...
```

Without `--tunnel-token` it leaves the tunnel or proxy to you and prints the
address to point it at.

A node behind a tunnel on another machine: turn on **Cloudflare Tunnel, or a proxy
on the node itself** in the node's settings. The panel and browsers then use port
443, the daemon listens on `127.0.0.1:8080` (or the port you pick), and the tunnel
points there. SFTP and game ports don't go through the tunnel.

`install.sh --help` lists every option. Downloads are checked against the
release's `SHA256SUMS`. `--from-source` builds from this repository instead.

## Releases and updates

Every push to `main` is built, tested and published as a release (`v0.1.0`,
`v0.1.1`, ...) with static Linux binaries for x86_64, aarch64, armv7, armv6,
i686, riscv64 and ppc64le, macOS and Windows panel builds, `.deb`/`.rpm`
packages, `install.sh`, `SHA256SUMS`, and Docker images at
`ghcr.io/rexsystems/ribbon` and `ghcr.io/rexsystems/ribbon-wings`. See
[.github/workflows/release.yml](.github/workflows/release.yml).

Updating:

- **Admin > Updates** shows the installed and newest version (checked every 6
  hours), every node's version, and updates the panel in one click.
- `ribbon update` / `ribbon-wings update` from a terminal, as root
  (`--check` only looks). The download is verified against `SHA256SUMS`,
  started once to check its version, then swapped in; the old binary stays as
  `ribbon.old`.

## Moving from Pterodactyl

On the panel machine:

```sh
bash install.sh --migrate-panel        # Pterodactyl in /var/www/pterodactyl
```

This copies every setting of Pterodactyl's `.env` that Ribbon uses (the key,
database, mail, backups, required two-factor authentication, allocation ranges,
limits...) into `/etc/ribbon/.env`, checks the schema, stops
Pterodactyl's queue worker and `schedule:run` cron job (Ribbon runs schedules
itself), starts Ribbon and points the existing nginx site at it, keeping a
backup of the old site file. Pterodactyl's files stay where they are, and the
database stays usable by Pterodactyl, so going back is a matter of restoring
the nginx file and starting `pteroq` again.

On each node, replacing Wings:

```sh
bash install.sh --migrate-node
```

Servers keep running in Docker during the swap.

By hand, the panel side is two commands:

```sh
ribbon import-pterodactyl --from /var/www/pterodactyl --to /etc/ribbon/.env
ribbon serve
```

## Commands

```
ribbon serve                  run the panel (default)
ribbon migrate                create the schema on an empty database, add default eggs
ribbon user:make              create a user (--admin for a root admin)
ribbon node:make              add this machine as a node (used by the installer)
ribbon database-host:setup    set up MariaDB here for game servers and add it to the panel (as root);
                              asks who may connect: this machine, some IPs, or everyone
ribbon database-host:make     add a database host that already exists
ribbon key:generate           write a new APP_KEY
ribbon setup                  write /etc/ribbon/.env (used by the installer)
ribbon import-pterodactyl     take over a Pterodactyl install's settings
ribbon check                  show the configuration and test the database
ribbon update                 update to the newest release (--check to only look)
ribbon listen                 show or change the listen address (--local: 127.0.0.1 + free port)
ribbon env:set KEY VALUE      change one setting in the env file

ribbon-wings                  run the node daemon (--auto-tls --tls-hostname for Let's Encrypt)
ribbon-wings configure        fetch this node's config from the panel
ribbon-wings diagnostics      print node diagnostics, optionally upload them
ribbon-wings update           update to the newest release
```

Configuration uses the same `.env` keys as Pterodactyl (`APP_URL`, `APP_KEY`,
`DB_*`, `MAIL_*`, `APP_TIMEZONE`, `TRUSTED_PROXIES`, `APP_API_*_RATELIMIT`)
plus `RIBBON_LISTEN` (default `127.0.0.1:8100`) and the `RIBBON_UPDATE_*`
settings. `TRUSTED_PROXIES` also accepts `cloudflare` and `private`.

Website: https://ribbon.rexsystems.me, full documentation: https://docs.rexsystems.me/ribbon/

## Layout

| Path | What |
| --- | --- |
| `crates/panel` | Ribbon Panel: axum + sqlx, embeds the web UI |
| `crates/daemon` | Ribbon Wings: Docker (bollard), websocket console, SFTP (russh), backups, transfers |
| `crates/updater` | Release checks and self-update shared by both binaries |
| `web/` | Web UI: Preact + TypeScript, built into `web/dist` and embedded in the panel |
| `site/` | The website, ribbon.rexsystems.me: plain HTML, published by Cloudflare Pages on every push |
| `installer/install.sh` | Install wizard, one-command installer and migration |
| `tests/compat/` | Side-by-side checks against a real Pterodactyl (same requests, diffed JSON) |
| `tests/e2e/` | Full stack run with only Ribbon: panel, two nodes, install, console, SFTP, backups, transfer |
| `tests/assistant/` | Checks the AI assistant on a running panel, with a made-up AI service |
| `tests/installer/` | Runs the install wizard on a clean machine and checks what it set up |
| `docs/API.md` | API notes and the Ribbon-only admin endpoints |

## Build

```sh
cd web && npm ci && npm run build && cd ..
cargo build --release            # target/release/ribbon and target/release/ribbon-wings
```

## Tests

`cargo test --workspace` runs the unit tests. The compatibility suites compare
Ribbon with a live Pterodactyl 1.15.3 on cloned databases: 226/226 Application
API checks, 264/264 Client API checks, 94/94 node API checks, plus 59/59 client
flows and a 76/76 full-stack run against real Docker containers.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems privately as
described in [SECURITY.md](SECURITY.md).

## License

MIT. Ribbon is a separate implementation that is compatible with Pterodactyl;
see [NOTICE](NOTICE) for the parts that come from Pterodactyl (default eggs and
the database schema, MIT, full text in [LICENSES/](LICENSES/)).
