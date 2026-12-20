#!/usr/bin/env bash
# Ubuntu 26.04 amd64: extract compilers into an isolated temporary directory.
set -euo pipefail
cd "$(dirname "$0")"
t=$(mktemp -d /tmp/kakao-code-review.XXXXXXXX)
mkdir -p "$t"/{cache,mod,rust}
curl -fLsS --retry 2 https://dl.google.com/go/go1.27.5.linux-amd64.tar.gz -o "$t/go.tar.gz"
echo "174b28eaedab04ef98bf14ee72d24122d14f66fcde618c76028b61d9f88fff91  $t/go.tar.gz" | sha256sum -c -
tar xzf "$t/go.tar.gz" -C "$t"
for project in mooo kakaobridge; do
    test "$(git -C "sources/$project" rev-parse HEAD)" = "$(cat "evidence/$project.commit")"
    (cd "sources/$project" && env -i PATH="$t/go/bin:/usr/bin:/bin" HOME="$t" GOPATH="$t/gopath" GOTOOLCHAIN=local GOPROXY=https://proxy.golang.org GOMODCACHE="$t/mod" GOFLAGS=-tags=goolm go mod download)
done
(
    cd "$t/rust"
    version=1.93.1+dfsg-0ubuntu6
    apt-get download "rustc-1.93=$version" "libstd-rust-1.93-dev=$version" "libstd-rust-1.93=$version"
    curl -fsSL --retry 2 https://ports.ubuntu.com/ubuntu-ports/pool/main/r/rustc-1.93/libstd-rust-1.93-dev_1.93.1+dfsg-0ubuntu6_arm64.deb -o arm.deb
    echo '937fe0da00b5d865b75c7742ad32cffc62ca98a115d59aa147f4d8bd1e6ca380  arm.deb' | sha256sum -c -
    for p in *.deb; do dpkg-deb -x "$p" .; done
)
printf '%s\n' "$t" > .review-tmp
