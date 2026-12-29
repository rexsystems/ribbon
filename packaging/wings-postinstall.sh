#!/bin/sh
set -e
mkdir -p /var/run/wings
# A machine that already runs Wings keeps /etc/pterodactyl; a new one uses /etc/ribbon-wings.
if [ -f /etc/pterodactyl/config.yml ] && [ ! -f /etc/ribbon-wings/config.yml ]; then cfg=/etc/pterodactyl/config.yml; else mkdir -p /etc/ribbon-wings; cfg=/etc/ribbon-wings/config.yml; fi
if command -v systemctl >/dev/null 2>&1; then systemctl daemon-reload || true; fi
echo "Ribbon Wings installed. Run 'ribbon-wings configure' (the command is on the node's Configuration tab in the panel) to write $cfg, then 'ribbon-wings service install'."
