#!/usr/bin/env python3
"""Client du service « distant » de R OS.

Envoie une commande signée (HMAC-SHA256) au port UDP 5141 et affiche la réponse,
après avoir vérifié la signature de chaque morceau.

    tools/rterm.py mem
    tools/rterm.py taches
    tools/rterm.py --attendre 120 version      # attend que le service réponde (démarrage)
"""
import argparse
import hashlib
import hmac
import os
import socket
import sys
import time

ICI = os.path.dirname(os.path.abspath(__file__))
RACINE = os.path.dirname(ICI)


def _local(cle, defaut):
    chemin = os.path.join(RACINE, "local.env")
    if os.path.isfile(chemin):
        with open(chemin, encoding="utf-8") as f:
            for ligne in f:
                ligne = ligne.strip()
                if ligne.startswith(cle + "="):
                    return ligne.split("=", 1)[1].strip()
    return defaut


def signe(cle: bytes, texte: bytes) -> str:
    return hmac.new(cle, texte, hashlib.sha256).hexdigest()


def demander_nonce(s, cible, cle):
    s.sendto(b"NONCE?", cible)
    data, _ = s.recvfrom(2048)
    parts = data.decode().split(" ")
    if len(parts) != 3 or parts[0] != "NONCE":
        raise RuntimeError(f"réponse inattendue : {data!r}")
    if not hmac.compare_digest(parts[2], signe(cle, f"NONCE {parts[1]}".encode())):
        raise RuntimeError("signature du numéro de session invalide (mauvaise clé ?)")
    return parts[1]


def executer(hote, port, cle, commande, delai=3.0):
    cible = (hote, port)
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(delai)
    nonce = demander_nonce(s, cible, cle)
    seq = time.time_ns() // 1000  # croissant, propre à chaque appel
    corps = f"CMD {nonce} {seq} {commande}".encode()
    s.sendto(f"CMD {nonce} {seq} {signe(cle, corps)} {commande}".encode(), cible)
    morceaux = {}
    while True:
        data, _ = s.recvfrom(2048)
        if data.startswith(b"ERR"):
            raise RuntimeError(data.decode())
        # OUT <seq> <part> <dernier> <hmac> <texte>
        tete, _, reste = data.partition(b" ")
        champs = data.split(b" ", 5)
        if champs[0] != b"OUT" or len(champs) < 5:
            continue
        rseq, part, dernier, mac = champs[1].decode(), int(champs[2]), champs[3], champs[4].decode()
        texte = champs[5] if len(champs) > 5 else b""
        entete = f"OUT {rseq} {part} {dernier.decode()} ".encode()
        if rseq != str(seq) or not hmac.compare_digest(mac, signe(cle, entete + texte)):
            raise RuntimeError("réponse dont la signature est invalide : ignorée")
        morceaux[part] = texte
        if dernier == b"1":
            break
    return b"".join(morceaux[i] for i in sorted(morceaux)).decode(errors="replace")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("commande", nargs="+")
    p.add_argument("--hote", default=_local("ROS_HOTE", "192.168.1.10"))
    p.add_argument("--port", type=int, default=5141)
    p.add_argument("--cle", default=os.path.join(ICI, "..", "secrets", "rterm.key"))
    p.add_argument("--attendre", type=float, default=0, help="secondes pendant lesquelles réessayer")
    a = p.parse_args()
    cle = bytes.fromhex(open(a.cle).read().strip())
    commande = " ".join(a.commande)
    fin = time.time() + a.attendre
    while True:
        try:
            sys.stdout.write(executer(a.hote, a.port, cle, commande))
            return 0
        except (socket.timeout, ConnectionRefusedError, OSError) as e:
            if time.time() >= fin:
                print(f"pas de réponse de {a.hote}:{a.port} ({e})", file=sys.stderr)
                return 1
            time.sleep(1)
        except RuntimeError as e:
            print(f"refusé : {e}", file=sys.stderr)
            return 2


if __name__ == "__main__":
    sys.exit(main())
