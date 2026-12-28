#!/bin/sh
set -e
id ribbon >/dev/null 2>&1 || useradd --system --home /var/lib/ribbon --shell /usr/sbin/nologin ribbon 2>/dev/null || adduser -S -h /var/lib/ribbon ribbon 2>/dev/null || true
mkdir -p /var/lib/ribbon/update /etc/ribbon
chown ribbon /var/lib/ribbon /var/lib/ribbon/update 2>/dev/null || true
chmod 0750 /var/lib/ribbon/update 2>/dev/null || true
if command -v systemctl >/dev/null 2>&1; then
  systemctl daemon-reload || true
  # One-click updates from Admin > Updates.
  systemctl enable --now ribbon-update.path >/dev/null 2>&1 || true
fi
echo "Ribbon installed. Run 'ribbon setup --url https://panel.example.com --db-password ...' then 'ribbon migrate' and 'systemctl enable --now ribbon'."
