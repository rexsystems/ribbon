# ribbon-wings

`ribbon-wings` is the node daemon of Ribbon. It is a from-scratch Rust implementation of
the Pterodactyl Wings API (tracking Wings 1.13): the same HTTP routes, JSON bodies,
websocket events, JWT claims, `config.yml` schema and panel callbacks. A node running
ribbon-wings can be driven by the stock Pterodactyl panel (the releases that pair with Wings
1.13; tested with 1.15.3) or by the Ribbon panel, and an existing Wings node can be
switched over in place.

It is a single static-ish binary (rustls only, no OpenSSL) that idles at roughly
15–20 MB RSS.

## What it does

- HTTP API with the Wings routes, auth (`Bearer <node token>`, constant-time compare),
  CORS and error JSON (`/api/system`, `/api/servers/*`, `/api/transfers`,
  `/download/*`, `/upload/file`, websocket at `/api/servers/{uuid}/ws`). Optional TLS
  via `api.ssl`.
- Docker environment through the Docker API: container naming/labels, the
  `pterodactyl_nw` network, port bindings (127.0.0.1 allocations bound to the docker
  interface), memory overhead multipliers, CPU/IO/PID limits, tmpfs, `/etc/machine-id`
  and passwd mounts, registry auth, `~image` local images, attach/re-attach, stats,
  stop signal/command handling, crash detection and restart, `done` detection.
- Egg support: installation containers (`{uuid}_installer`, `/mnt/server`,
  `/mnt/install`), install logs in `{log_directory}/install/{uuid}.log`, config file
  parsers (`properties`, `file`, `yaml`, `json`, `ini`, `xml`) with `{{server.*}}`,
  `{{env.*}}` and `{{config.docker.interface}}` placeholders, file denylists.
- Websocket console protocol (auth, logs, stats, commands, power, install output,
  backup/transfer events, token expiry, permission filtering, rate limits, 4409 on
  suspension).
- Filesystem jailed per server with `openat`-style resolution (symlinks cannot leave
  the server root), disk quotas, chmod/chown, copy/rename/delete, compress
  (`archive-<timestamp>.tar.gz`) and decompress (zip, tar, tar.gz, tar.bz2, tar.xz,
  single gz/bz2/xz files), remote pulls with internal-address blocking.
- SFTP server (password via panel, public keys, permissions, read-only mode, activity
  logging). The host key lives at `{data}/.sftp/id_ed25519` in the same format as
  Wings, so clients keep trusting the node after a switch.
- Backups to local disk or S3 (presigned multipart upload), `.pteroignore`-style ignore
  lists, write rate limit, restore (local and S3).
- Server transfers between nodes (source and destination side), activity log batching
  to the panel, `states.json` persistence, graceful shutdown and SIGHUP log reopen.

## Replacing Wings on a node

```sh
systemctl stop wings
install -m 755 ribbon-wings /usr/local/bin/ribbon-wings
# keep /etc/pterodactyl/config.yml as it is
systemctl edit --full wings   # change ExecStart to /usr/local/bin/ribbon-wings
systemctl start wings
```

Running servers are re-attached on boot (containers are not restarted), and servers
that were running before the daemon stopped are started again, exactly like Wings.
Server data, backups, archives and the SFTP host key are read from the same paths.

A minimal unit file:

```ini
[Unit]
Description=Ribbon node daemon
After=docker.service
Requires=docker.service

[Service]
User=root
WorkingDirectory=/etc/pterodactyl
LimitNOFILE=4096
ExecStart=/usr/local/bin/ribbon-wings
Restart=on-failure
RestartSec=5s

[Install]
WantedBy=multi-user.target
```

## Command line

```
ribbon-wings [--config /etc/pterodactyl/config.yml] [--debug] [--ignore-certificate-errors]
ribbon-wings configure --panel-url https://panel.example.com --token <application key> --node <id> [-c path] [--override] [--allow-insecure]
ribbon-wings diagnostics
ribbon-wings version
```

`configure` fetches `GET /api/application/nodes/{id}/configuration` and writes the
config file, like `wings configure`. Logs go to stdout and `{log_directory}/wings.log`;
`RIBBON_WINGS_LOG` accepts a `tracing` filter (for example `RIBBON_WINGS_LOG=debug,russh=info`).

## Differences from Wings

- If Docker cannot create the dual-stack `pterodactyl_nw` network (hosts with IPv6
  disabled in the kernel), ribbon-wings logs a warning and creates it IPv4-only instead of
  failing to boot.
- Pending activity logs are kept in `{root_directory}/activity.jsonl` rather than
  Wings' SQLite database (`wings.db`). Activity that Wings had not yet sent when it was
  stopped is not imported.
- `system.openat_mode` is accepted but ignored: path resolution always uses
  `openat`-based jailing.
- The version reported to the panel is the ribbon-wings version, so the stock panel shows
  the node as "not the latest Wings".
- Log output is formatted by `tracing`, not apex/log.

## Not implemented

- `diagnostics` prints a local report only; it does not upload it to a paste site.
- Automatic Let's Encrypt certificates (`--auto-tls`).
- S3 backup upload/restore is implemented but has only been tested against local
  backups, not a real S3 endpoint.

## Development

```sh
cargo build -p ribbon-wings --release
cargo test -p ribbon-wings
cargo clippy -p ribbon-wings --all-targets
```

Unit tests cover config parsing (including a config generated by a real panel),
startup variable handling, the egg config parsers, path jailing, JWT handling, the file
listing JSON shape and archive round trips. End-to-end behaviour was checked against a
stock Pterodactyl 1.15.3 panel (install, power, console, files, SFTP, backups and restore,
suspension, reinstall, crash restart, daemon restart re-attach, node-to-node transfer).
