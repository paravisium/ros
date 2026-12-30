#!/usr/bin/env bash
# Simule dans QEMU l'installation sur la partition EFI :
# Limine dans \EFI\ros\, config esp-limine.conf (reboot=N), lancement par le
# shell UEFI. Succès = R OS termine ses tests puis redémarre la machine
# (QEMU, lancé avec -no-reboot, quitte alors avec le code 0).
set -u
cd "$(dirname "$0")/.."
QEMU_BASE="$1"
IMG=build/esp-test.img
LOG=build/test-esp.log

rm -f "$IMG"
truncate -s 64M "$IMG"
mformat -i "$IMG" -F ::
mmd -i "$IMG" ::/EFI ::/EFI/ros
mcopy -i "$IMG" limine/BOOTX64.EFI ::/EFI/ros/BOOTX64.EFI
sed -e 's/reboot=[0-9]*/reboot=2/' -e 's/ shell//' -e 's/ gui//' boot/esp-limine.conf > build/esp-limine-test.conf
mcopy -i "$IMG" build/esp-limine-test.conf ::/EFI/ros/limine.conf
mcopy -i "$IMG" kernel/target/x86_64-unknown-none/release/rcore ::/EFI/ros/rcore
printf 'fs0:\r\n\\EFI\\ros\\BOOTX64.EFI\r\n' > build/startup.nsh
mcopy -i "$IMG" build/startup.nsh ::/startup.nsh

timeout 90 $QEMU_BASE -drive file="$IMG",format=raw,if=virtio -nic none -serial stdio -display none > "$LOG" 2>&1
code=$?
grep -aE "cmdline|RCORE:|redémarrage|PANIQUE|EXCEPTION" "$LOG"
echo "----"
if [ "$code" -eq 0 ] && grep -aq "→ reset" "$LOG"; then
  echo "TEST ESP : RÉUSSI (lancé depuis \\EFI\\ros, tests OK, redémarrage matériel OK)"
  exit 0
fi
echo "TEST ESP : ÉCHEC (code QEMU $code) — voir $LOG"
exit 1
