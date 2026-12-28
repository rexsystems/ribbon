# Full stack end-to-end test

`full_stack.py` proves the whole product works with only Ribbon software:
the `ribbon` panel and two `ribbon-wings` node daemons. No Pterodactyl panel or
Wings is involved.

What it does, starting from an empty database:

1. `ribbon setup`, `key:generate`, `migrate` (schema + default eggs) and
   `user:make --admin`, then `ribbon serve`.
2. Logs in through the web session flow and creates an application key and a
   client key with it.
3. Creates a location, two nodes and their allocations (Application API),
   fetches each node's configuration and starts a `ribbon-wings` per node with its
   data under `$E2E_DIR` (default `/tmp/rx-e2e`).
4. Imports a small egg (PTDL_v2) whose server is a shell script in the local
   `ribbon-wings/yolk:test` image, and creates a server (Application API).
5. Waits for the daemon to install it and report back (Remote API), starts it
   (Client API), uses the console websocket (auth, stats, output, commands),
   checks that the daemon rewrote `server.properties` from the egg's
   placeholders, lists/writes/reads files, checks the egg's file deny list,
   logs in over SFTP with the panel user (and is refused with a bad password),
   and checks that daemon activity (SFTP) reaches the panel.
6. Backs up (local `wings` driver), restores with truncation, then (if the
   `chrislusf/seaweedfs` image is present) restarts the panel with the S3
   driver against a throwaway SeaweedFS S3 gateway and does an S3 multipart
   backup and an S3 restore.
7. Runs a schedule with a command task, suspends (the daemon stops the server,
   power and SFTP are refused) and unsuspends.
8. Transfers the server to the second node, checks the panel side (node,
   allocations, transfer row), that the old node dropped it and that it runs on
   the new node with its config rewritten for the new port; then deletes it.

It prints a pass/fail table and exits non-zero on any failure.

## Running

Requirements: Docker, a MariaDB/MySQL reachable as root (by default the
`ptero-db` container on 127.0.0.1:3306, root/root), the `ribbon-wings/yolk:test`
(built from `tests/e2e/yolk`) and `alpine:3.20` images, built binaries, and
Python 3 with `paramiko` and `websockets`:

```sh
docker build -t ribbon-wings/yolk:test tests/e2e/yolk && docker pull alpine:3.20
python3 -m venv /tmp/rx-e2e-venv && /tmp/rx-e2e-venv/bin/pip install paramiko websockets
docker pull chrislusf/seaweedfs   # optional, enables the S3 steps
/tmp/rx-e2e-venv/bin/python tests/e2e/full_stack.py
```

Environment overrides: `RIBBON_BIN`, `RIBBON_WINGS_BIN`, `E2E_DIR`, `E2E_DB`,
`E2E_DB_HOST`, `E2E_DB_PORT`, `E2E_DB_USER`, `E2E_DB_PASS`, `E2E_PANEL_PORT`
(default 8103), `E2E_IMAGE`, `E2E_INSTALL_IMAGE`, `E2E_S3=0` (skip S3),
`E2E_S3_IMAGE`, `E2E_S3_PORT`, `E2E_KEEP=1` (leave everything running until
Enter is pressed). Daemons use ports 8180/2122 and 8181/2123 and allocations
27100-27105 / 27200-27205. The database named by `E2E_DB` is dropped and
recreated.
