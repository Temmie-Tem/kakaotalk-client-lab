#!/bin/bash
set -eu
cd "$(dirname "$0")"
case "$1" in readable|gdi) ;; *) exit 2;; esac
systemd-run --user --unit="kakao-lab-$1" --collect --property=LimitCORE=0 --property=UMask=0077 --working-directory="$PWD" \
 --setenv=DISPLAY="$DISPLAY" --setenv=XAUTHORITY="${XAUTHORITY:-$HOME/.Xauthority}" /usr/bin/python3 -u "$PWD/launch.py" "--$1"
