#!/usr/bin/env bash
# Démarre R OS une seule fois (UEFI BootNext), puis le firmware revient à Debian.
#   scripts/boot-once.sh          → programme BootNext et redémarre
#   scripts/boot-once.sh --dry    → programme BootNext sans redémarrer
set -euo pipefail
NUM=$(sudo efibootmgr | sed -n 's/^Boot\([0-9A-F]\{4\}\)\*\? R OS\(\s.*\)\?$/\1/p' | head -1)
[ -n "$NUM" ] || { echo "entrée R OS absente : lancer scripts/esp-install.sh"; exit 1; }
sudo efibootmgr --bootnext "$NUM" | grep -E '^BootNext|^BootOrder'
if [ "${1:-}" = "--dry" ]; then
  echo "BootNext programmé ; annuler avec : sudo efibootmgr --delete-bootnext"
  exit 0
fi
echo "redémarrage sur R OS…"
sudo systemctl reboot
