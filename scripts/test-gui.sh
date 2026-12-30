#!/usr/bin/env bash
# Démarre R OS en mode graphique dans QEMU, branche clavier + souris,
# tape une commande, déplace une fenêtre et prend des captures d'écran.
set -u
cd "$(dirname "$0")/.."
QEMU_BASE="$1"
ISO=build/ros-gui.iso
LOG=build/test-gui.log
MON=build/monitor-gui.sock
mon() { echo "$1" | socat - UNIX-CONNECT:$MON >/dev/null 2>&1; }
touche() { case "$1" in a) echo q;; q) echo a;; z) echo w;; w) echo z;; m) echo semicolon;; " ") echo spc;; *) echo "$1";; esac; }
taper() { local i; for ((i=0;i<${#1};i++)); do mon "sendkey $(touche "${1:$i:1}")"; sleep 0.08; done; mon "sendkey ret"; sleep 0.5; }
rm -f "$LOG" build/gui-*.ppm build/gui-*.png
timeout 120 $QEMU_BASE -cdrom $ISO -serial stdio -display none -vga std \
  -device qemu-xhci,id=xhci -monitor unix:$MON,server,nowait > "$LOG" 2>&1 &
QPID=$!
for _ in $(seq 1 600); do grep -aq "écran confié" "$LOG" 2>/dev/null && break; sleep 0.1; done
sleep 1
mon "device_add usb-kbd,bus=xhci.0,id=kb"
mon "device_add usb-mouse,bus=xhci.0,id=souris"
for _ in $(seq 1 100); do grep -aq "souris     : port" "$LOG" 2>/dev/null && break; sleep 0.1; done
sleep 1
mon "screendump build/gui-1.ppm"
taper "aide"
taper "mem"
# déplacer la fenêtre « Terminal » : aller sur sa barre de titre, glisser vers la droite
for _ in $(seq 1 20); do mon "mouse_move -40 -40"; sleep 0.02; done   # coin haut gauche
for _ in $(seq 1 4); do mon "mouse_move 25 13"; sleep 0.05; done        # barre de titre du Terminal (~200, 104)
mon "mouse_button 1"; sleep 0.2
for _ in $(seq 1 10); do mon "mouse_move 25 12"; sleep 0.05; done
mon "mouse_button 0"; sleep 0.5
mon "screendump build/gui-2.ppm"
sleep 0.5
# Bouton vert de la fenêtre « Système » (≈ 1040, 256) : agrandissement
mon "mouse_move 85 -24"; sleep 0.05; mon "mouse_move 85 -23"; sleep 0.2
mon "mouse_button 1"; sleep 0.1; mon "mouse_button 0"; sleep 1.5
mon "screendump build/gui-3.ppm"
sleep 0.3
mon "quit"
wait $QPID 2>/dev/null
grep -aE "souris|clavier    :|écran confié|PANIQUE|EXCEPTION|tuée" "$LOG"
for f in build/gui-1 build/gui-2 build/gui-3; do
  [ -f $f.ppm ] && python3 -c "
import sys
d=open('$f.ppm','rb').read()
# PPM P6 -> PNG minimal (zlib)
import zlib,struct
parts=d.split(b'\n',3); w,h=map(int,parts[1].split()); px=parts[3]
raw=b''.join(b'\x00'+px[y*w*3:(y+1)*w*3] for y in range(h))
def ch(t,b): return struct.pack('>I',len(b))+t+b+struct.pack('>I',zlib.crc32(t+b)&0xffffffff)
open('$f.png','wb').write(b'\x89PNG\r\n\x1a\n'+ch(b'IHDR',struct.pack('>IIBBBBB',w,h,8,2,0,0,0))+ch(b'IDAT',zlib.compress(raw,6))+ch(b'IEND',b''))
print('capture', '$f.png', w, 'x', h)"
done
