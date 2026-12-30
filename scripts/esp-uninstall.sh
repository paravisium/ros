#!/usr/bin/env bash
# Retire complètement R OS du disque : entrée UEFI + dossier /boot/efi/EFI/ros.
set -euo pipefail
for n in $(sudo efibootmgr | sed -n 's/^Boot\([0-9A-F]\{4\}\)\*\? R OS\(\s.*\)\?$/\1/p'); do
  sudo efibootmgr --bootnum "$n" --delete-bootnum >/dev/null && echo "entrée Boot$n supprimée"
done
sudo rm -rf /boot/efi/EFI/ros && echo "/boot/efi/EFI/ros supprimé"
