#!/usr/bin/env bash
# Prépare sous Debian l'espace disque de R OS : un fichier de 128 Mio
# écrit d'un seul tenant, verrouillé (chattr +i), dont on calcule la position
# exacte sur le disque. R OS n'écrira JAMAIS en dehors de cette fenêtre.
# Résultat : build/pfs.param contenant « pfs=<LBA>:<secteurs> ».
set -euo pipefail
cd "$(dirname "$0")/.."
F=/var/lib/ros/disque.img
TAILLE_MIO=128
if [ ! -f "$F" ] && [ -f /var/lib/paravisium/disque.img ]; then
  F=/var/lib/paravisium/disque.img
fi
if [ ! -f "$F" ]; then
  sudo mkdir -p /var/lib/ros
  sudo dd if=/dev/zero of="$F" bs=1M count=$TAILLE_MIO conv=fsync status=none
  sudo sync
  sudo chattr +i "$F"
  echo "fichier créé et verrouillé : $F"
fi
DEV=$(findmnt -n -o SOURCE --target "$F")        # ex. /dev/sda2
PART=$(basename "$DEV")
START=$(cat /sys/class/block/$PART/start)        # en secteurs de 512 o
BS=$(stat -f -c %S "$F")                          # taille de bloc du système de fichiers
# Morceaux du fichier (ordre logique) → fenêtres en secteurs absolus.
PARAM=$(sudo filefrag -v "$F" | awk -v st="$START" -v bs="$BS" '
  /^ *[0-9]+:/ { gsub(/\.\./," "); gsub(":"," ");
                 phys=$4; len=$6;
                 printf "%s%d:%d", (n++ ? "," : ""), st + phys*bs/512, len*bs/512 }')
N=$(echo "$PARAM" | tr ',' '\n' | wc -l)
[ "$N" -le 16 ] || { echo "ERREUR : trop de morceaux ($N > 16)"; exit 1; }
TOTAL=$(echo "$PARAM" | tr ',' '\n' | awk -F: '{s+=$2} END {print s}')
[ "$TOTAL" -eq $((TAILLE_MIO * 2048)) ] || { echo "ERREUR : total $TOTAL secteurs"; exit 1; }
echo "partition $DEV début $START, $N morceaux, $TOTAL secteurs"
echo "pfs=$PARAM" | tee build/pfs.param
