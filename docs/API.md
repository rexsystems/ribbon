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
| GET / PUT | `/api/application/theme` | `{ "look": {…} or null }`, the look made in Admin > Theme studio (null: default); `servers` is how everyone's server list looks: `cards`, `rows`, `details` or `compact`, and `serverStats` whether the numbers above it show. Also in `GET /api/ribbon/config` |
| POST | `/api/application/theme/images` | body is the image itself (PNG, JPEG, WebP, AVIF, GIF, SVG, up to 8 MiB), returns `{ "url" }`. Images no theme uses are removed after a day |
| GET | `/api/application/extensions` | the optional Minecraft extensions `{ "data": [{ "id", "name", "description", "enabled", "sources": { "fetch", "modrinth" } }] }`; `sources` only for the ones that search a site. Everything is off by default. The AI assistant is in the list too, as `assistant` |
| PATCH | `/api/application/extensions/{id}` | `{ "enabled": true, "sources": { "modrinth": true } }`, only what changes. Returns the same list |
| GET / PATCH | `/api/application/assistant` | the assistant's settings `{ "enabled", "everyone", "own", "chatgpt_everyone", "mcp", "notify", "level_users", "level_admins" (`look`, `ask`, `edit`, `full`), "groups": ["console", …], "daily" }`; `choices` lists the groups |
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
| GET | `/api/application/servers/{id}/transfer` | The last transfer, `attributes` null when there was none. `successful` is null while it runs. Adds `new_node_name`, `progress` (`state`, `stage`: `sending` or `finishing`, `bytes`, `total`, `progress` from 0 to 1, `error`; from the old node, also for five minutes after a failure) and `progress_supported` (false on a node that can't tell, null when it doesn't answer) |
| POST | `/api/application/servers/{id}/mounts` | `{ "mount_id" }`, DELETE `/mounts/{mount}` |

## Ribbon-only client routes

| Method | Path | Notes |
| --- | --- | --- |
| PUT | `/api/client/servers/{server}/startup/command` | `{ "startup": "node index.js" }`, null for the egg's own command. Needs `startup.update` and a server whose users may change it (`startup_editing` in the panel settings). Returns `{ "startup_command", "raw_startup_command" }` |
| GET | `/api/client?type=admin-all&include=owner` | For admins: each server also has `relationships.owner` (`id`, `uuid`, `username`, `email`, `name`). Servers come sorted by owner, your own first, and `filter[*]` also matches the owner's username, email and name. Ignored for everyone else |
| GET | `/api/client?arrange={sort}&closed={ids}` | The list in the caller's own order and groups. `sort` is `mine`, `name`, `running`, `cpu`, `memory`, `disk`, `newest` or `saved` (what the account last picked); it is right across pages, and usage comes from one request per node. Servers in the groups named in `closed` take no place on a page. Adds `meta.arrangement` (`{ "sort", "total", "groups", "sections": [{ "id", "name", "total", "servers": [uuid] }] }`, the sections of this page). With `include=owner` the order is within each owner and there are no sections |
| GET | `/api/client/server-list` | The whole order at once: `{ "version", "sort", "groups": [{ "id", "name", "servers": [{ "uuid", "identifier", "name", "node" }] }] }`. The group `rest` holds every server that is in no other one. `?type=admin-all` for admins |
| PUT | `/api/client/server-list` | `{ "sort" }` and/or `{ "version", "groups": [{ "id", "name", "servers": [uuid] }] }`. 409 when `version` isn't the newest any more. Servers the caller can't see are dropped, saved ones they can't see right now keep their place |
| GET | `/api/client/server-list/live?servers={identifiers}` | What the cards show, for up to 100 servers: state, usage, the last hour (`history`, one sample every `every` seconds, null before the first), the egg's name, for Minecraft `version`, `icon` and `players`, and with the permission for it `backup`, `next` (schedule) and `power` (who stopped it). `total` sums up the whole list |
| GET | `/api/client/servers/{server}/files/operations` | What the node is compressing, extracting, downloading or copying for the server, and what ended in the last five minutes: `id`, `kind` (`compress`, `decompress`, `pull`, `copy`), `state` (`running`, `done`, `failed`), `directory`, `files` (the first five), `file_count`, `checking` (an archive is first read through to see whether it fits), `bytes`, `total` (null while it isn't known), `progress` (0 to 1), `result` (the file that was made) and `error`. `meta.supported` is false on a node that can't tell, such as Pterodactyl's Wings: then only running downloads are listed, with `id` and `progress`. Needs `file.read` |
| GET | `/api/client/servers/{server}/backups/progress` | How far the backups being made and a restore are, also during the restore: `kind` (`backup`, `restore`), `backup` (its uuid), `state`, `stage` (`archiving`, `checksum`, `uploading`; `stopping`, `deleting`, `restoring`), `bytes`, `total`, `progress` and `error`. `meta.supported` is false on a node that can't tell. Needs `backup.read` |
| GET | `/api/client/servers/{server}/files/trash` | What was moved to the trash in the last 7 days: `id`, `path`, `size`, `directory`, `deleted_at` (Unix time). `meta`: `supported` (false on a node that has none), `size`, `days`. The trash counts toward the disk limit; the oldest entries go first when something doesn't fit. Needs `file.read` |
| POST | `/api/client/servers/{server}/files/trash` | `{ "root", "files": [] }`, like `files/delete`, but into the trash. 400 on a node that has none: it never deletes for good instead. `files/delete` always deletes for good. Needs `file.delete` |
| POST | `/api/client/servers/{server}/files/trash/restore` | `{ "entries": [id] }`, back to where they were. Returns `attributes.files`, their paths now: under another name when there is a new file. Needs `file.create` |
| POST | `/api/client/servers/{server}/files/trash/delete` | `{ "entries": [id] }` or `{ "all": true }`, for good. Needs `file.delete` |
| POST | `/api/client/servers/{server}/files/search` | `{ "directory", "query", "text", "case_sensitive" }`: names, and with `text` what is in the files. Up to 200 files with 20 lines each, for at most 20 seconds, files up to 16 MiB. Returns `files` (`path`, `directory`, `size`, `name`, `lines`: `line`, `text`, `start`, `end`), `searched`, `too_big` and `stopped` (`time`, `results` or null). One at a time for each server. Needs `file.read`, and `file.read-content` for `text` |
| GET | `/api/client/servers/{server}/console` | `{ "state", "lines": [] }`: the last 100 console lines, without a websocket. Needs `websocket.connect` |

`GET /api/client/servers/{server}/startup` adds `runs_code`, `startup_editable`
and `default_startup_command` to `meta` on those servers only.

`POST .../files/compress`, `.../files/decompress`, `.../files/copy` and `.../files/pull` take
`"background": true`: the answer is then 202 with `{ "object": "file_operation",
"attributes": { "id" } }` at once, and the work goes on in the list above. A node that
doesn't know it finishes first, and the answer is Pterodactyl's. Without it they all
answer exactly like Pterodactyl.

`GET .../files/contents` and `POST .../files/write` answer with the SHA-256 of the
content in `X-File-Hash`. With `?expect={hash}` (or `expect=none` for a new file)
`write` saves only when the file is still that one, and answers 409 with the code
`FileChangedException` when it isn't.

Orders and groups are personal and give no access to anything. They are in a table
of Ribbon's own, `ribbon_server_lists`, made when somebody first saves one. Without
`arrange`, `GET /api/client` answers exactly like Pterodactyl.

## Assistant (Ribbon only)

Off until an admin turns it on under Extensions; until then everything below
answers 403 and `GET /api/ribbon/config` has no `assistant` key (otherwise
`everyone` or `admins`). Paths start with `/api/client/assistant`.

| Method | Path | Notes |
| --- | --- | --- |
| GET | `/` | `{ "levels", "connections", "can_connect", "can_share", "chatgpt", "mcp" }` for the caller |
| GET | `/problems` | `{ "data": [{ "server", "name", "id", "kind": "crash" \| "error", "at", "title", "more" }] }`, what went wrong on the caller's own servers in the last day, one per server, newest first. `more` counts other errors that came with it. Empty while an admin has `notify` off |
| GET / POST | `/chats` | the caller's chats; POST `{ "text", "connection", "model", "level", "server" }` starts one. With `"problem"`, an `id` from above, the model also gets what the console printed |
| GET / DELETE | `/chats/{chat}` | |
| POST | `/chats/{chat}/messages` | same body as starting one. 409 while it is working |
| POST | `/chats/{chat}/decide` | `{ "tool", "allow" }`, the answer to a call with status `asking` |
| POST | `/chats/{chat}/stop` | |
| GET | `/chats/{chat}/events` | server-sent events: `{ "t": "chat" \| "end", "chat" }` the whole chat, `{ "t": "turn", "at", "turn" }` one turn replaced, `{ "t": "text" \| "thought", "d" }` added to the last one |
| POST | `/connections/check` | `{ "provider", "key", "url" }`, returns the models the key gives. `url` only for admins |
| POST | `/connections` | the same with `name`, `models` and (admins) `shared`. The key is never returned |
| PATCH / DELETE | `/connections/{id}` | `{ "name", "models", "shared" }`; GET `/connections/{id}/models` lists what it could offer |
| POST | `/chatgpt/begin` `/chatgpt/finish` | Sign in with ChatGPT; finish takes the `address` the browser ended up at |

`POST /mcp` is a Model Context Protocol server (streamable HTTP, answers as JSON)
with the same tools, for a client API key in `Authorization: Bearer`. It has to be
turned on in the assistant's settings.

Problems are found by Ribbon Wings, which keeps them in memory until somebody uses
a power action, and adds them as `problems` to `GET /api/servers` and
`GET /api/servers/{uuid}` on the node while there are any. Stock Wings doesn't
have them.

The assistant calls the panel's own API as the person, so permissions and the
activity log work as if they had done it. Out of its reach at every level:
accounts, API keys, panel and assistant settings, node tokens, websocket and
download links. Chats are in a table of Ribbon's own, `ribbon_assistant_chats`,
encrypted with `APP_KEY` like the keys in `settings::ribbon:assistant:*`.

## Extensions (Ribbon only)

Optional pages for Minecraft servers, turned on in the admin area under
Extensions. While all of them are off nothing below exists for clients (403) and
no Pterodactyl response changes. Once one is on, `GET /api/client/servers/{server}`
has `meta.extensions` (`[{ "id", "label" }]`): the ones that fit that server.

The settings are `settings::ribbon:ext:{id}:enabled`, `:fetch` and `:modrinth`
in the `settings` table. `settings::ribbon:ext:jar:{uuid}` remembers the server
jar Ribbon installed last.

All paths start with `/api/client/servers/{server}/extensions` and need the same
subuser permissions as doing it by hand in the file manager. `source` is `fetch`
or `modrinth`. The panel looks up every download address itself, checks its host
and the file's checksum, and lets the node download it.

| Method | Path | Permission | Notes |
| --- | --- | --- | --- |
| GET | (the path itself) | `file.read` | detected software, loaders and Minecraft version, and the sources that are on |
| GET / DELETE | `/job` | `file.read` / `file.create` | the running or last install `{ "job": { "id", "kind", "title", "status", "step", "done", "total", "error", "notes", "cancellable" } }`, or cancel it. One runs per server |
| GET | `/content/search` | `file.read` | `source`, `q`, `type` (`plugin`, `mod`), `loader` (`auto` for what runs here), `version`, `sort`, `page` |
| GET | `/content/{source}/{project}` | `file.read` | `{ "project", "body" }`, the description is Markdown |
| GET | `/content/{source}/{project}/versions` | `file.read` | each with `fits`, and `meta.recommended`. A dependency has `source` and `project_id` when the panel can install it, else maybe a `link` |
| GET | `/content/installed` | `file.read` | jars in `/plugins` and `/mods` |
| DELETE | `/content/installed` | `file.delete` | `{ "folder", "file" }` |
| GET | `/content/updates` | `file.read`, `file.read-content` | installed files recognised by hash, with newer versions |
| POST | `/content/install` | `file.create`, and `file.delete` to replace | `{ "items": [{ "source", "version", "replaces" }], "dependencies": true }`, returns the job |
| GET | `/modpacks/search`, `/modpacks/{source}/{project}`, `/modpacks/{source}/{project}/versions` | `file.read` | like content |
| GET | `/modpacks/{source}/{project}/versions/{version}/preview` | `file.read` | what the pack installs and which files it replaces |
| POST | `/modpacks/install` | `file.create`, `file.delete` | `{ "source", "version", "clean_mods", "optional", "loader", "switch_java" }` |
| GET | `/versions`, `/versions/{software}`, `/versions/{software}/{version}` | `file.read` | current version, versions, and builds with the Java they need |
| POST | `/versions` | `file.create`, `file.delete` | `{ "software", "version", "build", "switch_java" }`; `switch_java` also needs `startup.docker-image` |
| GET / POST | `/properties` | `file.read-content`, `file.create` to save | `{ "values": { "max-players": "50" } }`, only what changes |
| GET / POST | `/players` | `file.read-content`, and `control.console` (running) or `file.create` (stopped) to change | `{ "action", "name", "reason" }` with `whitelist_add`, `whitelist_remove`, `whitelist_on`, `whitelist_off`, `op`, `deop`, `ban`, `pardon`, `ban_ip`, `pardon_ip`, `kick` |

`GET /extensions/icon/{source}/{project}` (signed in) serves project icons
through the panel.
