#!/bin/bash
set -eu -o pipefail
umask 077
vm="$HOME/VMs/kakao-win11"
packages=(qemu-system-x86 qemu-system-gui qemu-system-modules-spice qemu-utils ovmf-generic swtpm swtpm-tools virt-viewer xorriso wimtools cabextract)
echo "Windows 11 VM | Ubuntu 가상화 도구 설치"
printf '  %s\n' "${packages[*]}"
echo '패키지만 설치합니다. 물리 디스크를 VM에 연결하지 않습니다.'
echo 'sudo 암호는 이 터미널에 직접 입력하세요.'
echo waiting > "$vm/run/host.status"
trap 'echo failed > "$vm/run/host.status"; echo "설치가 완료되지 않았습니다. 창을 닫아도 됩니다."' ERR
sudo -v
echo installing > "$vm/run/host.status"
sudo apt-get -y --no-remove --no-install-recommends install "${packages[@]}" 2>&1 | tee "$vm/logs/host-install.log"
echo done > "$vm/run/host.status"
echo '설치 완료. 창을 닫아도 됩니다.'
