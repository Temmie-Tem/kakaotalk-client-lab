#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
t=$(cat .review-tmp)
mkdir -p evidence
for project in kakaobridge mooo; do
    echo "Testing $project"
    git -C "sources/$project" rev-parse HEAD > "evidence/$project.commit"
    isolated() {
    bwrap --unshare-all --die-with-parent --new-session --clearenv \
      --ro-bind "$PWD/proof" /proof --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
      --ro-bind "$t/go" /go --ro-bind "$t/mod" /mod --bind "$t/cache" /cache \
      --ro-bind "$PWD/sources/$project" /src --chdir /src --proc /proc --dev /dev --tmpfs /tmp \
      --setenv HOME /tmp --setenv PATH /go/bin:/usr/bin:/bin --setenv GOENV off \
      --setenv GOCACHE /cache --setenv GOMODCACHE /mod --setenv GOPROXY off --setenv GOTOOLCHAIN local \
      --setenv GOMAXPROCS 6 --setenv GOFLAGS '-tags=goolm -mod=readonly' \
      "$@"
    }
    if [[ ${1:-} != vectors ]]; then
        isolated /go/bin/go test -count=1 -json ./... > "evidence/$project.jsonl" 2> "evidence/$project.stderr"
    fi
    if [[ $project == mooo ]]; then pkg=internal/continuity; else pkg=kknet; fi
    isolated /bin/sh -ec "cp -r /src /tmp/review; cd /tmp/review; cp /proof/${project}_test.go $pkg/review_test.go; go test -count=1 -run '^TestReviewVectors$' -v ./$pkg" > "evidence/$project.vectors"
done
grep -h '^VECTOR ' evidence/{mooo,kakaobridge}.vectors > evidence/cases.txt
