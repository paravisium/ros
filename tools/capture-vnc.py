#!/usr/bin/env python3
"""Capture d'écran de R OS par le bureau à distance (VNC dans le tunnel SSH).

    tools/capture-vnc.py sortie.png [clic x y] [touches "texte"]

Ouvre « ssh -L 5901:localhost:5900 ros@HOTE », demande une image
complète (encodage brut) et l'enregistre en PNG.
L'hôte vient de local.env (ROS_HOTE), sinon 192.168.1.10.
"""
import os, socket, struct, subprocess, sys, time

ICI = os.path.dirname(os.path.abspath(__file__))
RACINE = os.path.dirname(ICI)
PORT = 5901


def _hote():
    chemin = os.path.join(RACINE, "local.env")
    if os.path.isfile(chemin):
        with open(chemin, encoding="utf-8") as f:
            for ligne in f:
                ligne = ligne.strip()
                if ligne.startswith("ROS_HOTE="):
                    return ligne.split("=", 1)[1].strip()
    return "192.168.1.10"

def recv_exact(s, n):
    b = b""
    while len(b) < n:
        k = s.recv(n - len(b))
        if not k:
            raise EOFError("connexion fermée")
        b += k
    return b

def main():
    sortie = sys.argv[1]
    actions = sys.argv[2:]
    tunnel = subprocess.Popen([
        "ssh", "-N", "-o", "ExitOnForwardFailure=yes", "-o", "UserKnownHostsFile=" + os.path.join(RACINE, "secrets/known_hosts_ros"),
        "-o", "IdentitiesOnly=yes", "-i", os.path.expanduser("~/.ssh/id_ed25519"),
        "-L", f"{PORT}:localhost:5900", "ros@" + _hote()], stderr=subprocess.DEVNULL)
    try:
        s = None
        for _ in range(50):
            try:
                s = socket.create_connection(("127.0.0.1", PORT), timeout=10)
                v = recv_exact(s, 12)
                break
            except (OSError, EOFError):
                if s: s.close()
                s = None
                time.sleep(0.2)
        if s is None:
            sys.exit("pas de connexion VNC")
        s.sendall(b"RFB 003.008\n")
        n = recv_exact(s, 1)[0]
        types = recv_exact(s, n)
        s.sendall(b"\x01")
        assert struct.unpack(">I", recv_exact(s, 4))[0] == 0
        s.sendall(b"\x01")
        w, h = struct.unpack(">HH", recv_exact(s, 4))
        recv_exact(s, 16)
        l = struct.unpack(">I", recv_exact(s, 4))[0]
        nom = recv_exact(s, l).decode()
        print(f"{nom} : {w}×{h}")
        s.sendall(struct.pack(">BBHi", 2, 0, 1, 0))  # encodage brut
        # actions : clic x y / touches texte / attendre ms
        i = 0
        while i < len(actions):
            a = actions[i]
            if a == "clic":
                x, y = int(actions[i+1]), int(actions[i+2]); i += 3
                s.sendall(struct.pack(">BBHH", 5, 0, x, y)); time.sleep(0.05)
                s.sendall(struct.pack(">BBHH", 5, 1, x, y)); time.sleep(0.05)
                s.sendall(struct.pack(">BBHH", 5, 0, x, y))
            elif a == "molette":
                x, y, n = int(actions[i+1]), int(actions[i+2]), int(actions[i+3]); i += 4
                b = 8 if n > 0 else 16
                for _ in range(abs(n)):
                    s.sendall(struct.pack(">BBHH", 5, b, x, y)); s.sendall(struct.pack(">BBHH", 5, 0, x, y))
            elif a == "touches":
                for c in actions[i+1]:
                    k = {"\n": 0xff0d, "\b": 0xff08}.get(c, ord(c))
                    s.sendall(struct.pack(">BBHI", 4, 1, 0, k)); s.sendall(struct.pack(">BBHI", 4, 0, 0, k))
                i += 2
            elif a == "attendre":
                time.sleep(int(actions[i+1]) / 1000); i += 2
            else:
                sys.exit("action inconnue : " + a)
        time.sleep(0.3)
        s.sendall(struct.pack(">BBHHHH", 3, 0, 0, 0, w, h))
        img = bytearray(w * h * 3)
        t0 = time.time()
        recu = 0
        assert recv_exact(s, 1)[0] == 0
        recv_exact(s, 1)
        nr = struct.unpack(">H", recv_exact(s, 2))[0]
        for _ in range(nr):
            x, y, rw, rh, enc = struct.unpack(">HHHHi", recv_exact(s, 12))
            assert enc == 0, enc
            d = recv_exact(s, rw * rh * 4)
            recu += len(d)
            for yy in range(rh):
                ligne = d[yy * rw * 4:(yy + 1) * rw * 4]
                o = ((y + yy) * w + x) * 3
                img[o:o + rw * 3:3] = ligne[2::4]
                img[o + 1:o + rw * 3:3] = ligne[1::4]
                img[o + 2:o + rw * 3:3] = ligne[0::4]
        dt = time.time() - t0
        print(f"{nr} blocs, {recu / 1e6:.1f} Mo en {dt:.2f} s ({recu / 1e6 / max(dt, 1e-3):.1f} Mo/s)")
        from PIL import Image
        Image.frombytes("RGB", (w, h), bytes(img)).save(sortie)
        s.close()
    finally:
        tunnel.terminate()

main()
