#!/bin/sh
set -e
mkdir -p /etc/pterodactyl /var/run/wings
if command -v systemctl >/dev/null 2>&1; then systemctl daemon-reload || true; fi
echo "Ribbon Wings installed. Put the node config in /etc/pterodactyl/config.yml (or run 'ribbon-wings configure'), then 'systemctl enable --now ribbon-wings'."
