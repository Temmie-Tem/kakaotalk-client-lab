#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
dir=$(mktemp -d)
if [[ -f .review-tmp && -x $(cat .review-tmp)/rust/usr/bin/rustc-1.93 ]]; then
    root=$(cat .review-tmp)/rust/usr
    export LD_LIBRARY_PATH="$root/lib/x86_64-linux-gnu"
    compiler="$root/bin/rustc-1.93"
else
    compiler=rustc
fi
{
    "$compiler" -V
    "$compiler" --edition 2021 -O proof/state.rs -o "$dir/native"
    "$dir/native" "$dir"
    "$compiler" --edition 2021 -O proof/state.rs --target aarch64-unknown-linux-gnu -C linker=aarch64-linux-gnu-gcc -o "$dir/arm"
    file "$dir/arm"
    qemu-aarch64 -L /usr/aarch64-linux-gnu "$dir/arm" "$dir"
} | tee evidence/rust.txt
