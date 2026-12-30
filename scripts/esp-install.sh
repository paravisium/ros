#!/usr/bin/env bash
# Installe R OS dans la partition EFI (ESP) et crée l'entrée UEFI « R OS »
# SANS l'ajouter à l'ordre de démarrage : Debian reste le système par défaut.
#
# Ne touche ni à GRUB, ni à Debian, ni à l'ordre de démarrage.
# Fichiers créés : /boot/efi/EFI/ros/{BOOTX64.EFI,limine.conf,rcore}
set -euo pipefail
cd "$(dirname "$0")/.."

ESP=/boot/efi
DIR=$ESP/EFI/ros
KERNEL=kernel/target/x86_64-unknown-none/release/rcore

[ -f "$KERNEL" ] || { echo "noyau absent : lancer 'make' d'abord"; exit 1; }
mountpoint -q "$ESP" || { echo "$ESP n'est pas monté"; exit 1; }

# Disque et numéro de partition de l'ESP (ex. /dev/sda1 → /dev/sda, 1)
PART=$(findmnt -n -o SOURCE "$ESP")
DISK=/dev/$(lsblk -n -o PKNAME "$PART")
PARTNUM=$(cat /sys/class/block/$(basename "$PART")/partition)

sudo mkdir -p "$DIR"
sudo cp limine/BOOTX64.EFI "$DIR/BOOTX64.EFI"
# Clé du service distant : jamais dans le dépôt, injectée seulement dans la
# configuration installée sur la partition EFI (lisible par root uniquement).
KEYFILE=secrets/rterm.key
EXTRA=""
if [ -f "$KEYFILE" ]; then
  EXTRA="$EXTRA rkey=$(tr -d ' \n' < "$KEYFILE")"
  echo "clé du service distant injectée"
fi
# Fenêtre disque de R OS (fichier verrouillé préparé par scripts/fs-prepare.sh)
if [ -f build/pfs.param ]; then
  EXTRA="$EXTRA $(cat build/pfs.param)"
  echo "fenêtre disque injectée : $(cat build/pfs.param)"
fi
CONF=boot/esp-limine.conf
if [ -f local.env ]; then
  # shellcheck disable=SC1091
  . ./local.env
  [ -n "${ROS_IP:-}" ] && EXTRA="$EXTRA ip=$ROS_IP"
  [ -n "${ROS_GW:-}" ] && EXTRA="$EXTRA gw=$ROS_GW"
  [ -n "${ROS_DNS:-}" ] && EXTRA="$EXTRA dns=$ROS_DNS"
  [ -n "${ROS_LOG:-}" ] && EXTRA="$EXTRA log=$ROS_LOG"
  echo "adresses locales injectées depuis local.env"
fi
sed "s|^\(    cmdline: .*\)$|\1$EXTRA|" "$CONF" | sudo tee "$DIR/limine.conf" >/dev/null
sudo cp "$KERNEL" "$DIR/rcore"
sync
echo "fichiers copiés dans $DIR"

if ! sudo efibootmgr | grep -q '^Boot[0-9A-F]\{4\}\*\? R OS\(\s.*\)\?$'; then
  ORDER_BEFORE=$(sudo efibootmgr | sed -n 's/^BootOrder: //p')
  sudo efibootmgr --create-only --disk "$DISK" --part "$PARTNUM" \
       --label "R OS" --loader '\EFI\ros\BOOTX64.EFI' >/dev/null
  ORDER_AFTER=$(sudo efibootmgr | sed -n 's/^BootOrder: //p')
  [ "$ORDER_BEFORE" = "$ORDER_AFTER" ] || { echo "ATTENTION : BootOrder a changé, restauration"; sudo efibootmgr -o "$ORDER_BEFORE" >/dev/null; }
  echo "entrée UEFI R OS créée (hors BootOrder)"
fi
sudo efibootmgr | grep -E '^BootOrder|R OS'
