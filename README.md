# Ribbon

Ribbon is a game server panel written in Rust: **Ribbon Panel** (`ribbon`) and
the node daemon **Ribbon Wings** (`ribbon-wings`). It does everything
Pterodactyl does, speaks the same APIs, uses the same database and runs the
same eggs, so an existing Pterodactyl install switches over in place.

- **Fast and small.** One 13 MB binary per role, no PHP, no Redis, no queue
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

## Install

Fresh panel (Debian, Ubuntu, Fedora, Rocky, Alma; MariaDB, nginx and a Let's
Encrypt certificate are set up for you):

```sh
curl -sSL https://github.com/rexsystems/rexactyl/releases/latest/download/install.sh \
  | sudo bash -s -- --panel --domain panel.example.com --email you@example.com
```

A node (installs Docker and Ribbon Wings, then pulls its config from the panel):

```sh
curl -sSL https://github.com/rexsystems/rexactyl/releases/latest/download/install.sh \
  | sudo bash -s -- --node --panel-url https://panel.example.com --token ptla_... --node-id 1
```

`install.sh --help` lists every option. `--from-source` builds from this
repository instead of downloading release binaries.

## Moving from Pterodactyl

On the panel machine:

```sh
sudo bash install.sh --migrate-panel        # Pterodactyl in /var/www/pterodactyl
```

This copies `APP_KEY`, `APP_URL`, the database and mail settings from
Pterodactyl's `.env` into `/etc/ribbon/.env`, checks the schema, stops
Pterodactyl's queue worker and `schedule:run` cron job (Ribbon runs schedules
itself), starts Ribbon and points the existing nginx site at it, keeping a
backup of the old site file. Pterodactyl's files stay where they are, and the
database stays usable by Pterodactyl, so going back is a matter of restoring
the nginx file and starting `pteroq` again.

On each node, replacing Wings:

```sh
sudo bash install.sh --migrate-node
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
ribbon key:generate           write a new APP_KEY
ribbon setup                  write /etc/ribbon/.env (used by the installer)
ribbon import-pterodactyl     take over a Pterodactyl install's settings
ribbon check                  show the configuration and test the database

ribbon-wings                  run the node daemon
ribbon-wings configure        fetch this node's config from the panel
ribbon-wings diagnostics      print node diagnostics
```

Configuration uses the same `.env` keys as Pterodactyl (`APP_URL`, `APP_KEY`,
`DB_*`, `MAIL_*`, `TRUSTED_PROXIES`, `APP_API_*_RATELIMIT`) plus
`RIBBON_LISTEN` (default `127.0.0.1:8100`).

## Layout

| Path | What |
| --- | --- |
| `crates/panel` | Ribbon Panel: axum + sqlx, embeds the web UI |
| `crates/daemon` | Ribbon Wings: Docker (bollard), websocket console, SFTP (russh), backups, transfers |
| `web/` | Web UI: Preact + TypeScript, built into `web/dist` and embedded in the panel |
| `installer/install.sh` | One-command installer and migration |
| `tests/compat/` | Side-by-side checks against a real Pterodactyl (same requests, diffed JSON) |
| `tests/e2e/` | Full stack run with only Ribbon: panel, two nodes, install, console, SFTP, backups, transfer |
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

## License

MIT. Ribbon is a separate implementation that is compatible with Pterodactyl;
see [NOTICE](NOTICE) for the parts that come from Pterodactyl (default eggs and
the database schema).
