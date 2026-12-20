#!/bin/bash
set -eu
umask 077
cd "$(dirname "$0")"
test -n "${1:-}"
[[ "$1" =~ ^[0-9]{8}-[0-9]{6}$ ]]
test "$(cat "../runtime/$1/state")" = running
systemctl --user stop kakao-lab-panel.service || true
cp ../runtime/current ../runtime/previous
printf '%s\n' "$1" > ../runtime/current
bash panel.sh
