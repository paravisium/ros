#!/usr/bin/env bash
# Synchronise, compile, teste dans QEMU, installe sur la partition EFI du mini-PC
# et démarre R OS une fois. S'arrête à la première erreur. Le mini-PC doit être sous Debian.
set -euo pipefail
cd "$(dirname "$0")/../.."
if [ -f ros/local.env ]; then
  # shellcheck disable=SC1091
  . ros/local.env
fi
HOTE=${ROS_USER_DEBIAN:-agent}@${ROS_HOTE:-192.168.1.10}
tar czf - --exclude=ros/kernel/target --exclude=ros/kernel/target-test \
  --exclude=ros/userland/target --exclude=ros/navigateur/target --exclude=ros/build --exclude=ros/limine \
  --exclude=ros/tools/ssh-test/target --exclude=ros/moteur-js/target --exclude=ros/tools/banc/target ros | ssh -o BatchMode=yes $HOTE 'tar xzf - -C ~ 2>/dev/null'
ssh -o BatchMode=yes $HOTE "export SANS_DEMARRAGE=${SANS_DEMARRAGE:-};"' set -e; cd ~/ros; export PATH=$PATH:/usr/sbin
  make 2>&1 | grep -E "^error" -A8 && exit 1 || true
  make test 2>&1 | tail -1 | grep -q RÉUSSI || { echo "test QEMU en échec"; exit 1; }
  echo "compilation + test QEMU : OK"
  make test-gui 2>&1 | grep -q "capture build/gui-2.png" && echo "capture QEMU : build/gui-2.png"
  [ -n "${SANS_DEMARRAGE:-}" ] && exit 0
  make esp-install 2>&1 | grep -E "BootOrder"
  scripts/boot-once.sh 2>&1 | tail -1'
D=/tmp/claude-1000/-home-none-Documents-noyo/bf5feb99-499d-48fb-b179-a18211ee90ec/scratchpad/gui
mkdir -p "$D"; scp -q $HOTE:ros/build/gui-2.png "$D/derniere.png" 2>/dev/null || true
scp -q $HOTE:ros/build/gui-3.png "$D/agrandie.png" 2>/dev/null || true
