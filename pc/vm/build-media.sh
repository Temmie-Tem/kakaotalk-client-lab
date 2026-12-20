#!/bin/bash
# Repackage the Microsoft Korean retail ESD for use only with the lab's blank VM.
set -euo pipefail
umask 077
base=$(cd "$(dirname "$0")" && pwd)
vm="$HOME/VMs/kakao-win11"
cd "$vm/media"
export LC_ALL=C.UTF-8
test -f consumer.esd
echo '2bb9bc4cb05b166d8efb183ba19d462ec5b5e73d  consumer.esd' | sha1sum --check
test ! -e win11-pro.iso
wiminfo consumer.esd > "$vm/logs/images.txt"
wiminfo consumer.esd --extract-xml=images.xml
pro=$(python3 - <<'PY'
from xml.etree import ElementTree as ET
imgs=ET.parse('images.xml').findall('IMAGE')
assert 'Setup' in imgs[0].findtext('NAME') or 'Media' in imgs[0].findtext('NAME') or 'setup' in imgs[0].findtext('NAME').lower()
pro=[i for i in imgs if i.findtext('WINDOWS/EDITIONID')=='Professional' and i.findtext('WINDOWS/ARCH')=='9' and i.findtext('WINDOWS/LANGUAGES/DEFAULT').lower()=='ko-kr']
assert len(pro)==1
print(pro[0].get('INDEX'))
PY
)
echo "Windows 11 Pro edition $pro"
mkdir tree
wimapply consumer.esd 1 tree --no-acls >"$vm/logs/apply.log"
find tree -iname 'efisys*' -o -iname 'bootx64.efi'
cd tree
test -f efi/boot/bootx64.efi
test -f efi/microsoft/boot/efisys_noprompt.bin
test -d sources
test ! -e sources/boot.wim
echo 'boot'
wimexport ../consumer.esd 2 sources/boot.wim --compress=LZX --threads=4 >"$vm/logs/boot1.log"
wimexport ../consumer.esd 3 sources/boot.wim --boot --threads=4 >"$vm/logs/boot2.log"
echo 'install'
wimexport ../consumer.esd "$pro" sources/install.wim --compress=XPRESS --threads=4 >"$vm/logs/export.log"
wiminfo sources/install.wim 1 > "$vm/logs/pro.txt"
grep -i 'Windows 11 Pro' "$vm/logs/pro.txt"
if [ "$(stat -c%s sources/install.wim)" -ge 4294967295 ]; then
    wimsplit sources/install.wim sources/install.swm 3600 >"$vm/logs/split.log"
    mv sources/install.wim ../exported.wim
fi
cp "$base/setup-template.xml" Autounattend.xml
printf '[EditionID]\r\nProfessional\r\n[Channel]\r\nRetail\r\n[VL]\r\n0\r\n' >sources/ei.cfg
echo 'ISO'
genisoimage -quiet -udf -iso-level 3 -J -joliet-long -V WIN11_PRO_KO -e efi/microsoft/boot/efisys_noprompt.bin -no-emul-boot -o ../win11-pro.iso .
cd ..
xorriso -indev win11-pro.iso -report_el_torito plain > "$vm/logs/boot-iso.txt" 2>&1
grep 'UEFI' "$vm/logs/boot-iso.txt"
sha256sum win11-pro.iso >win11-pro.iso.sha256
stat -c%s win11-pro.iso >verified
