#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="$PWD/.cargo-home"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUNNER="qemu-aarch64 -L /usr/aarch64-linux-gnu"
export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
export AR_aarch64_unknown_linux_gnu=aarch64-linux-gnu-ar
target=aarch64-unknown-linux-gnu

{
    rustc -V
    echo "Native tests"
    cargo test -- --nocapture --test-threads=1
    echo "Tests on $target via QEMU"
    cargo test --target "$target" -- --nocapture --test-threads=1
    echo "Native Clippy"
    cargo clippy --all-targets -- -D warnings
    echo "Clippy for $target"
    cargo clippy --all-targets --target "$target" -- -D warnings
} 2>&1 | sed "s#$HOME#~#g" | tee results.txt
