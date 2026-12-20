#!/bin/bash
set -eu
cd "$(dirname "$0")"
systemd-run --user --unit=kakao-lab-panel --collect --property=LimitCORE=0 --property=UMask=0077 --working-directory="$PWD" \
    --setenv=DISPLAY="$DISPLAY" --setenv=XAUTHORITY="${XAUTHORITY:-$HOME/.Xauthority}" --setenv=WAYLAND_DISPLAY="$WAYLAND_DISPLAY" \
    /usr/bin/python3 "$PWD/panel.py"
