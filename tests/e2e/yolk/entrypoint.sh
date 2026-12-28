#!/bin/ash
cd /home/container || exit 1
export INTERNAL_IP=$(hostname -i 2>/dev/null | awk '{print $1}')
MODIFIED_STARTUP=$(echo "${STARTUP}" | sed -e 's/{{/${/g' -e 's/}}/}/g')
MODIFIED_STARTUP=$(eval echo "${MODIFIED_STARTUP}")
printf "\033[1m\033[33mcontainer@pterodactyl~ \033[0m%s\n" "$MODIFIED_STARTUP"
eval ${MODIFIED_STARTUP}
