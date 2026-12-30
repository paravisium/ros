# R OS

Système d'exploitation indépendant (ni Linux, ni POSIX) écrit en Rust `no_std` pour **x86_64 UEFI**.
Il embarque son propre noyau (**Rcore**), une isolation stricte par capacités, un bureau graphique, des applications bureautiques et un navigateur web avec moteur JavaScript isolé.

Développé et testé dans QEMU/KVM ainsi que sur matériel réel (mini-PC Intel N95, 4 cœurs, 8 Go de RAM).

![Bureau R OS](docs/screenshots/bureau.png)

## Aperçu

| Calculatrice | Notes (sur RFS) |
| :---: | :---: |
| ![Calculatrice](docs/screenshots/calculatrice.png) | ![Notes](docs/screenshots/notes.png) |

| Navigateur isolé (HTTPS, sans cookie ni JS par défaut) |
| :---: |
| ![Navigateur DuckDuckGo Lite](docs/screenshots/navigateur.png) |

## Fonctionnalités

### Noyau (Rcore)
- **Démarrage et architecture** : démarrage UEFI via Limine (protocole implémenté dans `kernel/src/limine.rs`), SMP sur les 4 cœurs, GDT/TSS par cœur, piles IST dédiées (`#DF`, NMI, `#MC`).
- **Mémoire et protections** : allocateur de pages physiques O(1), pagination 4 niveaux (HHDM en pages 2 Mio, W^X, NX, pages globales), SMEP, SMAP, UMIP et `CR0.WP`.
- **Ordonnanceur et isolation** : x2APIC + timer TSC-deadline à 1 kHz, ordonnanceur préemptif multi-cœurs (~46 ns de commutation sur N95), espace utilisateur ring 3 (`syscall`/`sysret` en ~88 ns), un espace d'adressage par programme.
- **Capacités et IPC** : table de poignées par tâche vérifiée à chaque appel système, IPC synchrone (~914 ns entre deux espaces d'adressage, réveil inter-cœurs par IPI), droit FPU/SSE/AVX accordé explicitement (`XSAVEOPT`). Une faute en ring 3 termine uniquement la tâche concernée.

### Matériel et stockage
- **PCI et stockage** : énumération PCI, pilote SATA AHCI (DMA, table GPT, ~530 Mo/s séquentiel sur SSD N95) et système de fichiers persistant **RFS**.
- **Périphériques** : contrôleur USB xHCI, clavier HID (disposition AZERTY française) et souris HID avec branchement à chaud, horloge temps réel CMOS.
- **Réseau** : pilote Realtek RTL8168/8111H, Ethernet, ARP, IPv4, ICMP (ping), UDP, résolveur DNS et pile TCP.

### Bureau et applications
- **Architecture graphique** : chaque fenêtre tourne dans un programme isolé en ring 3 communiquant par mémoire partagée et anneau d'événements non bloquant. Rendu logiciel 1920×1080 avec polices pré-rendues (Inter et JetBrains Mono), barre de menus et Dock.
- **Terminal** : commandes système (`aide`, `version`, `mem`, `cpu`, `taches`, `services`, `disque`, `reseau`, `temps`, `redemarrer`).
- **Moniteur système** : charge par cœur, consommation mémoire et liste des processus isolés en temps réel.
- **Notes** : éditeur de texte UTF-8 persistant sur RFS (ouverture, sauvegarde, recherche, annulation `Ctrl+Z` / `Ctrl+Y`).
- **Calculatrice** : opérations courantes, pourcentage, mémoire (`MC`, `MR`, `M+`, `M−`) et saisie au clavier.

### Navigateur web et JavaScript isolé
- **Rendu et réseau** : HTTP/1.1, **TLS 1.3** avec vérification des certificats, moteur HTML/CSS, décodage d'images PNG, JPEG, GIF et BMP, recherche DuckDuckGo Lite intégrée à la barre d'adresse.
- **Vie privée et sandbox** : aucun cookie ; JavaScript (**Boa**, en Rust) est désactivé par défaut et activable site par site. Il s'exécute dans un processus dédié (`moteur-js`) qui ne possède qu'une zone de mémoire partagée avec le navigateur — sans accès réseau, fichiers, écran ni entrées (`fetch`, `XMLHttpRequest` et `WebSocket` bloqués).

### Accès à distance
- **SSH-2** : échange de clés `curve25519-sha256` (`kex-strict`), signature `ssh-ed25519`, chiffrement `chacha20-poly1305@openssh.com`, authentification par clé publique uniquement.
- **Bureau à distance (VNC)** : serveur RFB 3.3–3.8 accessible uniquement via tunnel SSH (`-L 5900:localhost:5900`), encodages brut et Hextile, injection clavier/souris.

## Compiler et lancer

Dépendances : `rustup` (nightly), `qemu-system-x86`, `ovmf`, `xorriso`, `git`, `make`. Limine est récupéré automatiquement lors de la première compilation.

```bash
make            # compile le noyau, l'espace utilisateur et génère build/ros.iso
make run        # démarre dans QEMU/KVM en mode série (Ctrl-A X pour quitter)
make test       # lance la suite de tests automatisés dans QEMU/KVM
make test-gui   # démarre le bureau graphique dans QEMU et capture l'écran
make gdb        # lance QEMU en pause en attente de GDB sur :1234
```

### Démarrage sur matériel réel (UEFI)

```bash
make esp-install   # installe R OS sur la partition EFI sans modifier l'OS par défaut
make boot-once     # programme un démarrage unique (UEFI BootNext) puis redémarre
make esp-uninstall # retire l'entrée UEFI de R OS
```

## Structure du dépôt

```text
kernel/       Noyau Rcore en Rust no_std (boot, mémoire, ordonnanceur, capacités, pilotes, réseau)
userland/     Bureau graphique, terminal, moniteur système, Notes, Calculatrice, serveur SSH/VNC
navigateur/   Navigateur web isolé (HTTP/TLS 1.3, DOM, CSS, mise en page, décodeur d'images)
moteur-js/    Moteur JavaScript isolé (Boa) compilé pour la cible minimale R OS
boot/         Configurations Limine (QEMU et partition EFI)
scripts/      Tests QEMU/KVM, installation UEFI et préparation RFS
tools/        Utilitaires de développement, bancs d'essai et capture VNC
docs/         Captures d'écran et documentation
```

## Pistes d'évolution

- Prise en charge des hubs USB
- Décodage WebP/SVG et amélioration de la mise en page CSS dans le navigateur
- DNS-over-HTTPS
- Durcissement de la pile TCP pour un usage serveur

## Licence

Double licence au choix : **MIT** ([LICENSE-MIT](LICENSE-MIT)) ou **Apache-2.0** ([LICENSE-APACHE](LICENSE-APACHE)).

Les polices Inter et JetBrains Mono sont distribuées sous licence SIL Open Font License 1.1 ([userland/polices/LICENCES.md](userland/polices/LICENCES.md)).
