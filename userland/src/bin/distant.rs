//! Service « distant » : exécute les commandes du terminal reçues par le réseau,
//! uniquement si elles sont signées avec la clé secrète (HMAC-SHA256).
//!
//! Poignées : 0 = écran (pour montrer ce qui est exécuté), 1 = port UDP 5141,
//! 2 = clé secrète, 3 = informations système, 4 = redémarrage.
//! Aucun accès au clavier, au disque, ni aux autres programmes.
//!
//! Protocole (texte, un datagramme UDP par message) :
//!   client → « NONCE? »
//!   service → « NONCE <n> <hmac("NONCE <n>")> »            n : aléatoire, propre à ce lancement
//!   client → « CMD <n> <seq> <hmac("CMD <n> <seq> <commande>")> <commande> »
//!   service → « OUT <seq> <part> <dernier> <hmac("OUT <seq> <part> <dernier> " + texte)> <texte> »
//! `seq` doit croître strictement : un message intercepté ne peut pas être rejoué,
//! ni dans ce lancement (compteur) ni dans un autre (numéro de session différent).

#![no_std]
#![no_main]

use core::fmt::Write;
use ros_user::crypto::{eq_ct, hmac, to_hex};
use ros_user::{self as sys, cmd, print};

const ECRAN: u64 = 0;
const RESEAU: u64 = 1;
const SECRET: u64 = 2;
const INFOS: u64 = 3;
const ALIM: u64 = 4;

const PART: usize = 1200;

/// Tampon de sortie borné (taille N).
struct Sortie<const N: usize> {
    data: [u8; N],
    len: usize,
}
impl<const N: usize> Sortie<N> {
    fn new() -> Self {
        Self { data: [0; N], len: 0 }
    }
}
impl<const N: usize> Write for Sortie<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let n = s.len().min(self.data.len() - self.len);
        self.data[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

fn hex(key: &[u8; 32], parts: &[&[u8]]) -> [u8; 64] {
    let mut h = [0u8; 64];
    to_hex(&hmac(key, parts), &mut h);
    h
}

/// Envoie un texte en morceaux signés.
fn repondre(key: &[u8; 32], seq: &str, texte: &[u8]) {
    let parts = texte.len().div_ceil(PART).max(1);
    for p in 0..parts {
        let morceau = &texte[(p * PART).min(texte.len())..((p + 1) * PART).min(texte.len())];
        let mut entete = Sortie::<64>::new();
        let _ = write!(entete, "OUT {} {} {} ", seq, p, (p + 1 == parts) as u8);
        let h = hex(key, &[&entete.data[..entete.len], morceau]);
        let mut msg = [0u8; 1400];
        let mut n = 0;
        for s in [&entete.data[..entete.len], &h[..], b" ", morceau] {
            msg[n..n + s.len()].copy_from_slice(s);
            n += s.len();
        }
        sys::net_send(RESEAU, &msg[..n]);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut key = [0u8; 32];
    if sys::secret(SECRET, &mut key) < 0 {
        print!(ECRAN, "[distant] pas de clé secrète : service arrêté\n");
        sys::exit(1);
    }
    let nonce = sys::random_u64();
    let mut nonce_txt = Sortie::<16>::new();
    let _ = write!(nonce_txt, "{:016x}", nonce);
    let nonce_s = core::str::from_utf8(&nonce_txt.data[..nonce_txt.len]).unwrap_or("");
    let mut dernier_seq: u64 = 0;
    print!(ECRAN, "[distant] à l'écoute sur le port UDP 5141 (commandes signées HMAC-SHA256)\n");

    let mut buf = [0u8; 1472];
    loop {
        let Ok(n) = sys::net_recv(RESEAU, &mut buf) else {
            sys::sleep_ms(100);
            continue;
        };
        let Ok(msg) = core::str::from_utf8(&buf[..n]) else { continue };
        let msg = msg.trim_end();

        if msg == "NONCE?" {
            let mut r = Sortie::<128>::new();
            let _ = write!(r, "NONCE {}", nonce_s);
            let h = hex(&key, &[&r.data[..r.len]]);
            let _ = write!(r, " {}", core::str::from_utf8(&h).unwrap_or(""));
            sys::net_send(RESEAU, &r.data[..r.len]);
            continue;
        }

        // CMD <nonce> <seq> <hmac> <commande>
        let mut it = msg.splitn(5, ' ');
        let (Some("CMD"), Some(n_recu), Some(seq_s), Some(mac), commande) =
            (it.next(), it.next(), it.next(), it.next(), it.next().unwrap_or(""))
        else {
            sys::net_send(RESEAU, b"ERR format");
            continue;
        };
        let Ok(seq) = seq_s.parse::<u64>() else {
            sys::net_send(RESEAU, b"ERR format");
            continue;
        };
        let mut signe = Sortie::<1500>::new();
        let _ = write!(signe, "CMD {} {} {}", n_recu, seq, commande);
        let attendu = hex(&key, &[&signe.data[..signe.len]]);
        if !eq_ct(mac.as_bytes(), &attendu) || n_recu != nonce_s {
            print!(ECRAN, "[distant] message refusé (signature ou session invalide)\n");
            sys::net_send(RESEAU, b"ERR authentification");
            continue;
        }
        if seq <= dernier_seq {
            print!(ECRAN, "[distant] message rejoué refusé (seq {})\n", seq);
            sys::net_send(RESEAU, b"ERR rejeu");
            continue;
        }
        dernier_seq = seq;

        print!(ECRAN, "[distant] commande reçue : « {} »\n", commande);
        let mut sortie = Sortie::<4096>::new();
        let caps = cmd::Caps { infos: INFOS, fichiers: Some(5) };
        let action = cmd::run(commande.trim(), &mut sortie, &caps);
        match action {
            cmd::Action::Continue => repondre(&key, seq_s, &sortie.data[..sortie.len]),
            cmd::Action::Quit => {
                repondre(&key, seq_s, "Service distant terminé (le gestionnaire le relance).\n".as_bytes());
                sys::exit(0);
            }
            cmd::Action::Reboot => {
                repondre(&key, seq_s, "Redémarrage…\n".as_bytes());
                sys::sleep_ms(200); // laisser partir la réponse
                let r = sys::reboot(ALIM);
                print!(ECRAN, "[distant] redémarrage refusé : {}\n", sys::error_name(r));
            }
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    print!(ECRAN, "\n[distant] panique\n");
    sys::exit(101)
}
