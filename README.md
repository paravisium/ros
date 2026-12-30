# R OS

Noyau de système d'exploitation indépendant (pas Linux, pas POSIX), en Rust `no_std`,
pour x86_64 UEFI. Machine cible : mini-PC Intel N95 (Alder Lake-N, 4 cœurs, 8 Go LPDDR5).

Licence : MIT ou Apache-2.0, au choix.

Les secrets (clés SSH, clé du terminal distant) restent dans `secrets/`, hors dépôt.
Les adresses du réseau local se placent dans `local.env` (voir `local.env.example`).

## Licence

Ce projet est distribué sous double licence MIT ou Apache-2.0.
Voir `LICENSE-MIT` et `LICENSE-APACHE`. Les polices Inter et JetBrains Mono
restent sous SIL Open Font License 1.1 (`userland/polices/LICENCES.md`).

## Construire et tester (sur le mini-PC)

```bash
make test   # démarre dans QEMU/KVM, vérifie la sortie, code 0 = succès
make run    # démarre et laisse tourner (Ctrl-A X pour quitter)
make gdb    # QEMU en pause ; dans un autre terminal :
            #   gdb kernel/target/x86_64-unknown-none/release/rcore -ex 'target remote :1234'
```

Dépendances : rustup nightly, qemu-system-x86, ovmf, xorriso, git, make.
Limine (binaire, branche `v11.x-binary`) est téléchargé automatiquement.

## État

Phase 1 (démarrage) :
- [x] Démarrage UEFI via Limine (protocole écrit à la main, `kernel/src/limine.rs`)
- [x] Console framebuffer + port série
- [x] Identification CPU, fréquence TSC (CPUID ou étalonnage PIT)
- [x] Carte mémoire physique
- [x] IDT + exceptions CPU (#DE #BP #UD #DF #GP #PF)
- [x] Test automatisé QEMU + première mesure (coût d'un trap)
- [ ] Démarrage sur le N95 réel (clé USB)

Phase 2 (fondations) :
- [x] GDT + TSS par cœur, pile IST1 pour la double faute
- [x] Allocateur de pages physiques O(1) (pile intrusive + régions « bump »)
- [x] Tables de pages du noyau : HHDM en pages 2 Mio, W^X, NX, pages globales
- [x] Protections CPU : SMEP, SMAP, UMIP, CR0.WP
- [x] x2APIC (MSR) + timer TSC-deadline 1 kHz sans dérive, latence mesurée
- [x] Verrou à tickets, données par cœur via GS
- [x] Démarrage des 4 cœurs (Limine MP)

Réseau et machine réelle :
- [x] Démarrage unique sur le N95 réel via UEFI BootNext (`make esp-install && make boot-once`), retour automatique à Debian
- [x] Redémarrage matériel (0xCF9 / 8042 / triple faute), paramètre `reboot=N`
- [x] Bus PCI, pilote RTL8168/8111H (XID 541) avec reprise en main OOB
- [x] Ethernet + ARP + IPv4 + UDP : journal complet envoyé à `log=IP:port`, y compris en cas de panique

Phase 3 (architecture) :
- [x] Tâches + ordonnanceur préemptif (une file par cœur, tick 1 ms) — commutation 46 ns sur le N95
- [x] Espace utilisateur ring 3, un espace d'adressage par programme, syscall/sysret — 88 ns aller-retour
- [x] Cœur courant via RDPID/TSC_AUX (pas de GS ni de swapgs, FSGSBASE désactivé)
- [x] Capacités : table de poignées par tâche, droits vérifiés à chaque appel
- [x] Isolation : une faute en ring 3 tue la tâche, jamais le noyau
- [x] IPC synchrone call / recv / reply_recv — 914 ns aller-retour entre 2 espaces d'adressage

Limites de la phase 3 corrigées :
- [x] FPU/SSE/AVX = droit accordé au lancement : XSAVE/XSAVEOPT pour les tâches qui l'ont ;
      registres effacés + CR0.TS armé pour les autres (instruction FPU → tâche tuée, aucune fuite)
- [x] Piles IST dédiées pour NMI et #MC (en plus de #DF)
- [x] Libération des tâches terminées (pile, FPU, espace d'adressage) — test : 50 cycles, 0 page perdue
- [x] Réveil inter-cœurs par IPI — IPC entre 2 cœurs : 3,8 µs (au lieu de jusqu'à 1 ms)

Phase 4 (services matériels) :
- [x] Fenêtre MMIO non cachée, recherche PCI par classe
- [x] Pilote AHCI en LECTURE SEULE (aucune commande d'écriture) : IDENTIFY, READ DMA EXT, table GPT
      — SSD du N95 : 513-538 Mo/s séquentiel, 35 µs par lecture 4 Kio aléatoire
- [x] USB xHCI (reprise firmware, reset, Enable Slot / Address Device, descripteurs, noms)
- [x] Clavier HID boot, disposition AZERTY française (AltGr, Maj, retour arrière)
      — testé sur le N95 avec un récepteur Logitech sans fil
- [x] Journal réseau en continu (chaque ligne envoyée dès son affichage)
- [ ] Hubs USB (seuls les périphériques branchés directement sont vus)
- [x] Branchement à chaud USB (clavier via commutateur KVM : retrait / retour détectés)
- [x] Programmes utilisateur en Rust (`userland/`), chargeur ELF dans le noyau
- [x] Gestionnaire de services : lance avec capacités, relance après fin ou faute
- [x] Terminal R OS (ring 3, 4 poignées : écran, clavier, infos, redémarrage) :
      aide, version, mem, cpu, taches, services, disque, reseau, temps, echo, effacer,
      plante, quitter, redemarrer — testé sur le N95
- [x] Tâches noyau « usb » (clavier, 4 ms) et « reseau » (réception + journal, 20 ms), sommeil des tâches
- [x] Accès à distance : service « distant » (ring 3, 5 poignées) sur UDP 5141,
      commandes et réponses signées HMAC-SHA256, numéro de session + compteur (anti-rejeu).
      Client : `tools/rterm.py <commande>` ; clé : `secrets/rterm.key` (hors dépôt),
      injectée à l'installation dans la config EFI (lisible par root seulement), masquée à l'affichage.
      Limite : authentifié mais NON chiffré (le contenu circule en clair sur le réseau local).
- [x] Garde-fou `maxtime=N` : retour automatique à Debian après N secondes
- [ ] SSH (chiffrement X25519 / ChaCha20-Poly1305 / Ed25519, pile TCP)
- [x] Souris USB (boot), clavier + souris sur le même récepteur, file d'événements d'entrée
- [x] Capacités « écran graphique » (projection du framebuffer en write-combining via PAT)
      et « entrées » ; allocation de mémoire pour les programmes (128 Mio max)
- [x] Bureau graphique (ring 3, 4 poignées) : fond, barre du haut, horloge, fenêtres
      déplaçables / fermables, terminal intégré, fenêtre Système, curseur — testé sur le N95
      en 1920×1080 ; `make test-gui` (captures d'écran QEMU dans build/gui-*.png)
- [x] Une fenêtre = un programme isolé : zones de mémoire partagée attribuées par capacité,
      anneau d'événements sans appel bloquant (une application ne peut pas figer le bureau)
- [x] RFS : système de fichiers persistant dans un fichier Debian verrouillé (chattr +i), 7 morceaux
      vérifiés ; le pilote refuse toute écriture hors de ces fenêtres (`scripts/fs-prepare.sh`)
- [x] TCP minimal (une connexion, retransmission, numéros de génération)
- [x] SSH 2 : curve25519-sha256 + kex-strict, ssh-ed25519, chacha20-poly1305@openssh.com,
      authentification par clé uniquement (`secrets/authorized_keys`) ; testé avec OpenSSH
      (`tools/ssh-test` : même code sous Linux)
- [x] Interface façon macOS : polices Inter / JetBrains Mono pré-rendues (atlas à la compilation),
      texte lissé, coins arrondis, ombres douces, barre de menus et Dock floutés, curseur lissé,
      heure réelle (RTC CMOS, heure de Paris)
- [x] Réseau client : 8 connexions TCP (écoute SSH + sortantes), propriétaire vérifié par connexion,
      cache ARP + passerelle, résolveur DNS (box par défaut), réponse au ping
- [x] Réseau stable : file de réception 256 trames vidée toutes les 5 ms, surveillance de la carte
- [x] Boutons de fenêtre : rouge = fermer (relance à neuf), orange = réduire, vert = plein écran
- [x] Navigateur v0.1 (programme isolé, 2 poignées) : HTTP/1.1, redirections, chunked, HTML
      (titres, paragraphes, listes, liens cliquables, entités), défilement ; sans cookie ni JavaScript
- [x] Navigateur : TLS 1.3 avec vérification des certificats
- [x] Navigateur : images PNG, JPEG, GIF et BMP (balises `<img>` et `background-image`)
- [ ] Navigateur : DNS-over-HTTPS (Mullvad DNS), WebP, SVG

Depuis le bureau, ouvrez **Notes** dans le menu ou le Dock. La liste de gauche ouvre un fichier d’un clic. **Nouveau**, **Enregistrer**, **Chercher**, **Supprimer**. Ctrl+S enregistre, Ctrl+F cherche, Ctrl+N crée un document, Ctrl+Z annule, Ctrl+Y rétablit. Les documents sont des fichiers texte UTF-8 de 64 Kio maximum sur le disque RFS.

**Calculatrice** est dans le menu et le Dock : opérations +, −, ×, ÷, pourcent, mémoire (MC, MR, M+, M−), clavier numérique.

Dans le navigateur, cliquez dans la barre pour remplacer son contenu. Entrée ouvre une adresse ou envoie les mots saisis à DuckDuckGo Lite. Échap annule la saisie en cours.

Utilisation interactive : `make esp-install && make boot-once` (ligne de commande `gui` : bureau, `shell` : terminal texte) ; le terminal reste actif
jusqu'à la commande `redemarrer` (retour à Debian), locale ou à distance :

    tools/rterm.py --attendre 60 version   # attend que R OS réponde
    tools/rterm.py taches
    tools/rterm.py redemarrer
    ssh -o UserKnownHostsFile=secrets/known_hosts_ros ros@192.168.1.10 taches

## Arborescence

```
kernel/src/   main.rs arch.rs limine.rs gdt.rs idt.rs apic.rs smp.rs pmm.rs paging.rs
              cpu.rs console.rs fb.rs serial.rs sync.rs
boot/         limine.conf
scripts/      test.sh
```

## Bureau à distance (VNC dans SSH)

Le serveur SSH de R OS accepte une redirection vers `localhost:5900`, où tourne
un serveur VNC (RFB 3.3–3.8, encodages brut et Hextile). Aucun port VNC n'est
ouvert sur le réseau : tout passe dans le tunnel SSH chiffré, authentifié par
clé ed25519.

```bash
ssh -N -L 5900:localhost:5900 -o UserKnownHostsFile=secrets/known_hosts_ros ros@192.168.1.10
# puis un client VNC (TigerVNC, Remmina…) sur localhost:5900
```

- Image : le bureau copie chaque image composée dans la zone partagée n°3
  (compteur impair pendant la copie) ; seuls les blocs 64×64 modifiés sont envoyés.
- Entrées : clavier (keysyms X11) et souris absolue, injectés par l'appel
  système 30 (droit d'écriture sur « entrées », sans droit de lecture).
- Capture automatique : `tools/capture-vnc.py sortie.png [clic x y] [touches "texte"] [attendre ms]`.

## JavaScript isolé (moteur-js)

JavaScript est **coupé par défaut**. Le bouton « JS » de la barre du
navigateur l'autorise pour le site affiché (liste en mémoire, oubliée au
redémarrage).

- Le moteur (Boa, en Rust) tourne dans un **programme séparé** dont la seule
  capacité est la zone partagée n°4 : ni réseau, ni fichiers, ni écran, ni
  entrées, ni informations système.
- Le navigateur télécharge lui-même les scripts, envoie page + scripts au
  moteur, qui les exécute sur sa copie du DOM et renvoie le HTML obtenu.
  Les clics sur les éléments écoutés (`addEventListener`, `onclick`) sont
  transmis au moteur.
- `fetch`, `XMLHttpRequest`, `WebSocket` sont refusés ; pas de cookies ;
  `localStorage` en mémoire seulement ; agent utilisateur générique.
- Boucles infinies coupées (limite d'itérations de Boa) ; le navigateur
  n'attend pas plus de 20 s.
- Compilation : bibliothèque standard de Rust reconstruite (`-Zbuild-std`)
  pour une cible minimale (`moteur-js/x86_64-ros-js.json`, configuration
  « zkvm » sans fils d'exécution) ; les quelques fonctions système attendues
  sont fournies dans `moteur-js/src/systeme.rs`.
- Banc d'essai sur la machine de développement : `tools/banc-js`.
