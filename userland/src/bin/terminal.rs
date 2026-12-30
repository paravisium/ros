//! Terminal R OS : premier service en espace utilisateur.
//!
//! Il ne possède que les poignées accordées par le gestionnaire de services :
//!   0 = écran (écriture), 1 = clavier (lecture), 2 = informations système,
//!   3 = redémarrage.
//! Il ne peut rien faire d'autre : pas d'accès au disque, au réseau, ni aux
//! autres programmes.

#![no_std]
#![no_main]

use ros_user::{self as sys, cmd, print};

const ECRAN: u64 = 0;
const CLAVIER: u64 = 1;
const INFOS: u64 = 2;
const ALIM: u64 = 3;

const LIGNE_MAX: usize = 120;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    sys::write(ECRAN, b"\x0c");
    print!(ECRAN, "R OS v0.1.0 — noyau Rcore\n");
    print!(ECRAN, "Terminal en espace utilisateur (ring 3), 4 poignées : écran, clavier, infos, redémarrage.\n");
    print!(ECRAN, "Tapez « aide » pour la liste des commandes.\n\n");

    let mut ligne = [0u8; LIGNE_MAX * 4];
    loop {
        print!(ECRAN, "ros> ");
        let n = lire_ligne(&mut ligne);
        let texte = core::str::from_utf8(&ligne[..n]).unwrap_or("").trim();
        executer(texte);
    }
}

/// Lit une ligne au clavier avec écho et retour arrière.
fn lire_ligne(buf: &mut [u8]) -> usize {
    let mut n = 0;
    let mut nb_car = 0;
    loop {
        let Some(c) = sys::read_key(CLAVIER) else {
            print!(ECRAN, "\n(clavier indisponible)\n");
            sys::sleep_ms(1000);
            continue;
        };
        match c {
            '\n' => {
                sys::write(ECRAN, b"\n");
                return n;
            }
            '\x08' => {
                if nb_car > 0 {
                    // retirer le dernier caractère UTF-8
                    n -= 1;
                    while n > 0 && buf[n] & 0xC0 == 0x80 {
                        n -= 1;
                    }
                    nb_car -= 1;
                    sys::write(ECRAN, b"\x08");
                }
            }
            c if !c.is_control() && nb_car < LIGNE_MAX => {
                let mut tmp = [0u8; 4];
                let s = c.encode_utf8(&mut tmp);
                buf[n..n + s.len()].copy_from_slice(s.as_bytes());
                n += s.len();
                nb_car += 1;
                sys::write(ECRAN, s.as_bytes());
            }
            _ => {}
        }
    }
}

fn executer(ligne: &str) {
    let caps = cmd::Caps { infos: INFOS, fichiers: Some(4) };
    match cmd::run(ligne, &mut sys::Out(ECRAN), &caps) {
        cmd::Action::Continue => {}
        cmd::Action::Quit => {
            print!(ECRAN, "Au revoir.\n");
            sys::exit(0);
        }
        cmd::Action::Reboot => {
            print!(ECRAN, "Redémarrage…\n");
            let r = sys::reboot(ALIM);
            print!(ECRAN, "refusé : {}\n", sys::error_name(r));
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    print!(ECRAN, "\n[terminal] panique\n");
    sys::exit(101)
}
