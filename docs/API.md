# Ribbon HTTP API

Ribbon speaks the **Pterodactyl v1 API**. Every route of the Application API
(`/api/application/*`), the Client API (`/api/client/*`) and the Remote API used
by nodes (`/api/remote/*`) has the same path, method, request body, query
parameters (`include`, `filter[...]`, `sort`, `page`, `per_page`) and response
shape as Pterodactyl 1.x. Existing API keys (`ptla_…`, `ptlc_…` and legacy
48-character keys) keep working after a migration.

Responses use the Fractal style:

```json
{ "object": "server", "attributes": { … }, "meta": { … } }
{ "object": "list", "data": [ … ], "meta": { "pagination": { "total": 1, "count": 1, "per_page": 50, "current_page": 1, "total_pages": 1, "links": {} } } }
```

Errors:

```json
{ "errors": [ { "code": "NotFoundHttpException", "status": "404", "detail": "The requested resource could not be found on the server." } ] }
```

## Browser session (used by the web UI)

Same flow as Pterodactyl's web UI.

| Method | Path | Body | Notes |
| --- | --- | --- | --- |
| GET | `/sanctum/csrf-cookie` | | 204, sets the `XSRF-TOKEN` cookie |
| POST | `/auth/login` | `{ "user": "name or email", "password": "…", "g-recaptcha-response": null }` | `{ "data": { "complete": true, "intended": "/", "user": {…} } }` or `{ "data": { "complete": false, "confirmation_token": "…" } }` when 2FA is on |
| POST | `/auth/login/checkpoint` | `{ "confirmation_token": "…", "authentication_code": "123456" }` or `{ "confirmation_token": "…", "recovery_token": "…" }` | same as a complete login |
| POST | `/auth/logout` | | 204 |
| POST | `/auth/password` | `{ "email": "…" }` | `{ "status": "…" }` |
| POST | `/auth/password/reset` | `{ "token", "email", "password", "password_confirmation" }` | `{ "success": true, "redirect_to": "/" }` |

Every non-GET request made with the session cookie must send the
`X-XSRF-TOKEN` header with the value of the `XSRF-TOKEN` cookie (axios does
this by default). Session requests may also call `/api/client/*`, and, when the
user is a root admin, `/api/application/*` with full permissions.

`GET /api/ribbon/config` (no auth) returns the site settings the UI needs:

```json
{ "name": "Ribbon", "locale": "en", "version": "0.1.0", "recaptcha": { "enabled": false, "site_key": "" } }
```

## Ribbon additions to the Application API

These routes do not exist in Pterodactyl 1.x's Application API (Pterodactyl
only offers them in its server-rendered admin pages). They follow the same
Fractal shapes and permissions. Only root admins (session) or application keys
can call them.

| Method | Path | Notes |
| --- | --- | --- |
| GET | `/api/application/overview` | `{ "version", "counts": { "users", "servers", "nodes", "locations", "nests", "eggs" } }` |
| GET | `/api/application/update` | `{ "current", "commit", "arch", "repository", "check": { "current", "latest", "update_available", "release_url", "notes", "published_at", "checked_at", "error" }, "self_update": { "available", "reason" }, "commands": { "panel", "wings" }, "status": { "state", "message", "version", "updated_at" } }`. `check` is the last background check (every 6 hours) or null |
| POST | `/api/application/update/check` | checks GitHub now, same body as above |
| POST | `/api/application/update` | `{ "version": "v0.1.4" }` (optional, default newest). Queues a one-click update for `ribbon-update.service`; signed-in root admins only, not API keys. 409 when one-click updates aren't set up or an update is running |
| GET / PATCH | `/api/application/settings` | `{ "app_name", "locale", "require_2fa" (0 none, 1 admins, 2 all), "recaptcha_enabled", "recaptcha_site_key", "recaptcha_secret_key" (write only), "mail_from_address", "mail_from_name", "startup_editing" (`off`, `code` or `all`: which servers let their users change the startup command, default `code`, the language eggs), "eula_auto_accept" (write `eula=true` to `eula.txt` before every start, for eggs with the `eula` feature), "allocation_auto_enabled", "allocation_auto_start", "allocation_auto_end", "client_allocations_enabled" }` |
| GET / PUT | `/api/application/theme` | `{ "look": {…} or null }`, the look made in Admin > Theme studio (null: default). Also in `GET /api/ribbon/config` |
| POST | `/api/application/theme/images` | body is the image itself (PNG, JPEG, WebP, AVIF, GIF, SVG, up to 8 MiB), returns `{ "url" }`. Images no theme uses are removed after a day |
| GET / POST | `/api/application/api-keys` | application keys of the calling admin. POST `{ "memo", "allowed_ips": [], "r_servers": 0-3, … }` returns the key once in `meta.secret_token` |
| DELETE | `/api/application/api-keys/{identifier}` | |
| POST / PATCH | `/api/application/nodes[/{id}]` | Pterodactyl's route with one extra optional field, `daemon_local_port` (1-65535, null removes it), for a node behind Cloudflare Tunnel or a proxy on the same machine. With `behind_proxy` on, the node's configuration then has `api.host` 127.0.0.1 and this port, while the panel and browsers keep using `daemon_listen` (443). Node objects include the field only when it is set |
| GET | `/api/application/nodes/{id}/system` | live node info from the daemon `{ "online": true, "version", "kernel_version", "architecture", "os", "cpu_count" }` |
| POST | `/api/application/nodes/{id}/reset-token` | new daemon token, returns the new configuration |
| GET / POST | `/api/application/database-hosts` | `object: database_host`; POST `{ "name", "host", "port", "username", "password", "node_id": null }` |
| GET / PATCH / DELETE | `/api/application/database-hosts/{id}` | |
| GET / POST | `/api/application/mounts` | `object: mount` `{ "id", "uuid", "name", "description", "source", "target", "read_only", "user_mountable" }` |
| GET / PATCH / DELETE | `/api/application/mounts/{id}` | include `eggs,nodes,servers` |
| POST / DELETE | `/api/application/mounts/{id}/eggs` `/nodes` | body `{ "eggs": [1,2] }` / `{ "nodes": [1] }` |
| GET / POST | `/api/application/egg-library` | the eggs bundled with the panel `{ "data": [{ "key", "nest", "name", "author", "description", "installed" }] }`; POST `{ "eggs": ["languages/python"] }` adds them, returns `{ "added" }` |
| POST | `/api/application/nests` | `{ "name", "description" }` |
| PATCH / DELETE | `/api/application/nests/{id}` | |
| POST | `/api/application/nests/{id}/eggs` | create from fields like the egg object |
| POST | `/api/application/nests/{id}/eggs/import` | body is a Pterodactyl egg export (`PTDL_v1` or `PTDL_v2`) |
| PATCH / DELETE | `/api/application/nests/{id}/eggs/{egg}` | |
| GET | `/api/application/nests/{id}/eggs/{egg}/export` | Pterodactyl `PTDL_v2` egg JSON |
| POST | `/api/application/nests/{id}/eggs/{egg}/variables` | `{ "name", "description", "env_variable", "default_value", "user_viewable", "user_editable", "rules" }` |
| PATCH / DELETE | `/api/application/nests/{id}/eggs/{egg}/variables/{variable}` | |
| POST | `/api/application/servers/{id}/transfer` | `{ "node_id", "allocation_id", "allocation_additional": [] }` |
| POST | `/api/application/servers/{id}/mounts` | `{ "mount_id" }`, DELETE `/mounts/{mount}` |

## Ribbon-only client routes

| Method | Path | Notes |
| --- | --- | --- |
| PUT | `/api/client/servers/{server}/startup/command` | `{ "startup": "node index.js" }`, null for the egg's own command. Needs `startup.update` and a server whose users may change it (`startup_editing` in the panel settings). Returns `{ "startup_command", "raw_startup_command" }` |

`GET /api/client/servers/{server}/startup` adds `runs_code`, `startup_editable`
and `default_startup_command` to `meta` on those servers only.
