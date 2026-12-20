#!/usr/bin/env bash
# Regenerates vectors/*.json by running mooo's Go codec on synthetic inputs.
# mooo is copied to a scratch directory; sources/mooo is never modified.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
go=${GO:-$root/.toolchain/go/bin/go}
src=$root/sources/mooo
tmp=$(mktemp -d)
trap 'chmod -R u+w "$tmp" 2>/dev/null; rm -rf "$tmp"' EXIT
cp -r "$src" "$tmp/mooo"
cp "$here/vectors-gen/loco_vectors_test.go" "$tmp/mooo/internal/protocol/loco/"
cp "$here/vectors-gen/booking_vectors_test.go" "$tmp/mooo/internal/protocol/booking/"
mkdir -p "$here/vectors"
cd "$tmp/mooo"
export GOFLAGS="-tags=goolm" GOTOOLCHAIN=local GOPATH="$tmp/gopath" GOCACHE="$tmp/cache"
export VECTOR_OUT="$here/vectors"
"$go" test -count=1 -run '^TestEmit' ./internal/protocol/loco ./internal/protocol/booking
# The real loco and booking suites must still pass with the generators added.
"$go" test -count=1 ./internal/protocol/loco ./internal/protocol/booking
git -C "$src" rev-parse HEAD > "$here/vectors/mooo.commit"
"$go" version > "$here/vectors/go.version"
