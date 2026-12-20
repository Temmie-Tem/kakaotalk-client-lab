#!/bin/bash
set -eu
cd "$(dirname "$0")"
umask 077
if systemctl --user is-active --quiet kakao-lab-live.service; then
    echo 'An existing instance is running.'; exit 1
fi
systemd-run --user --unit=kakao-lab-live --collect --property=LimitCORE=0 --property=UMask=0077 --working-directory="$PWD" \
    --setenv=DISPLAY="$DISPLAY" --setenv=XAUTHORITY="${XAUTHORITY:-$HOME/.Xauthority}" /usr/bin/python3 -u "$PWD/launch.py"
