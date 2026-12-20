#!/bin/bash
set -eu
cd "$(dirname "$0")"
wine_dir="${WINE_DIR:-$HOME/.local/share/Steam/steamapps/common/Proton - Experimental/files}"
sha256sum --check evidence/sha256.txt
test -x "$wine_dir/bin/wine"
options=()
if [[ ${1:-} = software ]]; then
    options=(--setenv QT_QUICK_BACKEND software)
fi
timeout -k 3s 90s bwrap --unshare-all --die-with-parent --new-session --clearenv "${options[@]}" \
 --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
 --ro-bind /etc/fonts /etc/fonts --ro-bind /etc/ld.so.cache /etc/ld.so.cache --ro-bind /etc/localtime /etc/localtime \
 --ro-bind /usr/share/zoneinfo /usr/share/zoneinfo --ro-bind "$wine_dir" /wine \
 --ro-bind "$PWD/tools/usr/bin/Xvfb" /Xvfb --ro-bind "$PWD/extracted" /dist --ro-bind "$PWD/observe.py" /observe.py \
 --proc /proc --dev /dev --tmpfs /tmp --tmpfs /var --tmpfs /run --dir /tmp/home --chdir /tmp \
 --setenv PATH /wine/bin:/usr/bin:/bin --setenv HOME /tmp/home --setenv USER tester --setenv LANG C.UTF-8 \
 --setenv WINEPREFIX /tmp/home/prefix --setenv WINEDEBUG 'err+all,warn-all,fixme-all' \
 --setenv DISPLAY :96 --setenv XDG_RUNTIME_DIR /tmp/home --setenv LIBGL_ALWAYS_SOFTWARE 1 \
 /bin/bash -ec 'chmod 700 /tmp/home; /Xvfb :96 -screen 0 1280x900x24 -nolisten tcp -noreset &
 sleep 0.5; wine --version; cat /proc/net/dev; wine wineboot -i; cp /wine/lib/vkd3d/x86_64-windows/*.dll /wine/lib/wine/icu/x86_64-windows/*.dll "$WINEPREFIX/drive_c/windows/system32/"; echo "Wine initialized"; python3 -u /observe.py'
