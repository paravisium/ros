#!/usr/bin/env bash
# Démarre R OS dans QEMU et vérifie la sortie série.
# Succès : le noyau écrit 0x10 sur isa-debug-exit → QEMU sort avec 33.
set -u
QEMU_CMD="$1"
LOG=build/test-serial.log
rm -f "$LOG"
# Clavier simulé (QEMU « sendkey ») : touches US, donc on inverse les lettres
# qui changent de place en AZERTY (a↔q, z↔w, m sur la touche « ; »).
touche() {
  case "$1" in
    a) echo q ;; q) echo a ;; z) echo w ;; w) echo z ;; m) echo semicolon ;; .) echo shift-comma ;;
    " ") echo spc ;; *) echo "$1" ;;
  esac
}
taper() {
  local mot="$1" i
  for ((i=0; i<${#mot}; i++)); do
    echo "sendkey $(touche "${mot:$i:1}")" | socat - UNIX-CONNECT:build/monitor.sock >/dev/null 2>&1
    sleep 0.08
  done
  echo "sendkey ret" | socat - UNIX-CONNECT:build/monitor.sock >/dev/null 2>&1
  sleep 0.6
}
attendre() { # attend qu'un texte apparaisse N fois dans le journal
  for _ in $(seq 1 300); do
    [ "$(grep -ac "$1" "$LOG" 2>/dev/null)" -ge "$2" ] && return 0
    sleep 0.1
  done
}
(
  attendre "ros> " 1
  # Branchement à chaud, comme un commutateur KVM : le clavier arrive après le démarrage.
  echo "device_add usb-kbd,bus=xhci.0,id=kb" | socat - UNIX-CONNECT:build/monitor.sock >/dev/null 2>&1
  attendre "clavier    : port" 1
  sleep 0.3
  taper "help"
  taper "mem"
  taper "tasks"
  taper "echo hello ros"
  taper "write note.txt hello persistent"
  taper "ls"
  taper "cat note.txt"
  taper "rm missing.txt"
  taper "crash"
  attendre "ros> " 6
  taper "services"
  taper "reboot"
) &
timeout 90 $QEMU_CMD > "$LOG" 2>&1
code=$?
wait
cat "$LOG"
echo "----"
for attendu in "aucun clavier pour l'instant" "clavier    : port" "Commands:" "Physical memory" "terminal (user)" "hello ros" \
               "RFS       :" "\"note.txt\" written" "note.txt .* 16 bytes" "file not found" "killed by kernel after a fault" "restarts: 1" "redémarrage demandé par"; do
  if ! grep -aq "$attendu" "$LOG"; then
    echo "TEST : ÉCHEC (terminal : « $attendu » absent)"
    exit 1
  fi
done
if [ "$code" -eq 33 ] && grep -q "RCORE: phase4 OK" "$LOG"; then
  echo "TEST : RÉUSSI"
  exit 0
fi
echo "TEST : ÉCHEC (code QEMU $code)"
exit 1
