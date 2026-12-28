# Security policy

## Reporting a vulnerability

Please don't open a public issue for security problems. Report them privately
through GitHub: open the repository's **Security** tab and choose
**Report a vulnerability**. Include what you found, how to reproduce it and
which version you tested (`ribbon --version`, `ribbon-wings --version`).

You'll get an answer within a few days. Once a fix is released, the advisory is
published with credit to you unless you'd rather stay anonymous.

## Supported versions

Ribbon publishes a release for every change to `main`, and fixes go into the
next release. Only the newest release is supported, so update with
`sudo ribbon update` / `sudo ribbon-wings update` (or **Admin > Updates**).

## Scope

In scope: the panel (`ribbon`), the node daemon (`ribbon-wings`), the web UI,
the installer and the release workflow. Bugs in Pterodactyl itself, in eggs
written by others or in game server software are out of scope, but tell us if
Ribbon makes one of them worse.
