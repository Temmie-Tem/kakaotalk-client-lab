#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
compiler=${RUSTC:-rustc}
tmp=$(mktemp -d)
trap 'rm -f "$tmp/native" "$tmp/arm"; rmdir "$tmp"' EXIT
"$compiler" -V
"$compiler" --edition=2021 -Dwarnings --test src/lib.rs -o "$tmp/native"
echo "Host $(uname -m)"
"$tmp/native" --test-threads=1
if [[ ${1:-} == --arm64 ]]; then
    "$compiler" --edition=2021 -Dwarnings --test src/lib.rs --target aarch64-unknown-linux-gnu -C linker=aarch64-linux-gnu-gcc -o "$tmp/arm"
    echo "QEMU Linux AArch64"
    qemu-aarch64 -L /usr/aarch64-linux-gnu "$tmp/arm" --test-threads=1
fi
