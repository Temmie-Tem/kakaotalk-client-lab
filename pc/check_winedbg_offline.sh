#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
wine_dir="${WINE_DIR:-$HOME/.local/share/Steam/steamapps/common/Proton - Experimental/files}"
test -x "$wine_dir/bin/wine"
output=$(timeout -k 3s 90s bwrap --unshare-all --die-with-parent --new-session --clearenv  \
 --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
 --ro-bind /etc/fonts /etc/fonts --ro-bind /etc/ld.so.cache /etc/ld.so.cache --ro-bind /etc/localtime /etc/localtime \
 --ro-bind /usr/share/zoneinfo /usr/share/zoneinfo --ro-bind "$wine_dir" /wine \
 --ro-bind "$PWD/tools/usr/bin/Xvfb" /Xvfb  \
 --proc /proc --dev /dev --tmpfs /tmp --tmpfs /var --tmpfs /run --dir /tmp/home --chdir /tmp \
 --setenv PATH /wine/bin:/usr/bin:/bin --setenv HOME /tmp/home --setenv USER tester --setenv LANG C.UTF-8 \
 --setenv WINEPREFIX /tmp/home/prefix --setenv WINEDEBUG '-all' \
 --setenv DISPLAY :96 --setenv XDG_RUNTIME_DIR /tmp/home --setenv LIBGL_ALWAYS_SOFTWARE 1 \
 /bin/bash -ec '
    set -o pipefail
    chmod 700 /tmp/home
    mkdir -m 1777 /tmp/.X11-unix
    /Xvfb :96 -screen 0 1280x900x24 -nolisten tcp -noreset &
    sleep 0.5
    wine --version
    cat /proc/net/dev
    wine wineboot -i
    wineserver -w
    printf "bt\ncont\n" | timeout -k 2s 16s wine winedbg.exe cmd.exe /c exit 0
    wineserver -w
 ' 2>&1) || { printf '%s\n' "$output" >&2; exit 1; }
printf '%s\n' "$output"
grep -q 'Backtrace:' <<<"$output"
grep -q 'in ntdll' <<<"$output"
grep -q 'has terminated' <<<"$output"
