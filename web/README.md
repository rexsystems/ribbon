# Rexactyl web UI

The browser front end of Rexactyl: the user area (servers, console, files, databases,
schedules, users, backups, network, startup, settings, activity, account) and the admin
area (`/admin`). It talks to the panel over the Pterodactyl v1 Client and Application APIs
plus the Rexactyl additions in `../docs/API.md`.

Stack: Vite, Preact, TypeScript, wouter (history routing), `@preact/signals`, plain CSS
with variables (dark and light themes). Heavy parts are split out and only loaded when
needed: xterm.js for the console, CodeMirror 6 (and each language mode) for the editors.
Charts are hand-written SVG. Nothing is loaded from a CDN.

## Develop

```sh
npm install
npm run dev                                       # proxies to http://127.0.0.1:8100
REXACTYL_API=http://127.0.0.1:8090 npm run dev    # any Pterodactyl-compatible panel
```

The dev server proxies `/api`, `/auth/*` (non-HTML requests), `/sanctum` and `/install.sh`
to `REXACTYL_API` and rewrites `Origin`/`Referer` so session and XSRF checks see a
same-origin request. Page loads (`GET` with `Accept: text/html`) are served by Vite.
The console websocket is not proxied: the browser connects straight to the node, like in
production.

No backend handy? Run the mock panel (in-memory data plus a fake daemon websocket):

```sh
npm run mock                                      # http://127.0.0.1:8111, login admin / Password123
REXACTYL_API=http://127.0.0.1:8111 npm run dev
```

## Build

```sh
npm run build     # tsc --noEmit, then vite build into dist/
```

`dist/index.html` plus `dist/assets/*` (hashed), `dist/theme.js` and `dist/favicon.svg`.
The Rust panel embeds `web/dist`, serves it at `/` and returns `index.html` for any
unknown non-API `GET` (SPA fallback). `GET /auth/login`, `/auth/password` and
`/auth/password/reset/:token` are UI pages and must fall back to `index.html` too; only
the `POST`s under `/auth` are API calls. There are no inline scripts, so a strict
`script-src 'self'` CSP works (the console needs `connect-src` for the nodes' `wss://`).

## Structure

```
src/
  main.tsx, app.tsx        entry, top-level routes, auth gate
  lib/                     http client (XSRF, errors), signals store, hooks (useApi cache),
                           websocket manager, formatters, file helpers, YAML writer, lazy(),
                           servers (shared server index and power states for the top bar),
                           motion (enter fades, number tweens; off with prefers-reduced-motion), md5
  api/                     client.ts (Client API), admin.ts (Application API), fractal helpers
  components/              ui.tsx (buttons, fields, modals, menus, tables bits), Shell (top bar with
                           server switcher, status, activity and account menus; sidebar, toasts),
                           CommandPalette (Ctrl/Cmd+K), Logo (the T-rex mark, SVG), Chart (SVG),
                           CodeEditor (CodeMirror), ActivityList
  pages/auth               sign in + 2FA checkpoint, forgot and reset password
  pages/Dashboard.tsx      server list with live usage
  pages/account            account, 2FA, API keys, SSH keys, activity
  pages/server             per-server pages; Console and FileEditor are separate chunks
  pages/admin              admin area
  styles/                  base (tokens, themes), ui, layout, pages
dev/mock-server.mjs        mock backend for development
```

Theme: `data-theme` on `<html>`, chosen by `public/theme.js` before first paint (saved
choice, else the system setting). All colors are CSS variables in `styles/base.css`; the
accent is amber orange (`#f08a3e` dark, `#cc5d14` light) and the logo mark takes its colors
from the `--mark-*` variables. Motion is CSS transitions plus the small helpers in
`lib/motion.tsx` (transform and opacity only, 140 to 300 ms, disabled for reduced motion).
