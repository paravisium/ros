//! Commandes communes au terminal local et au service distant.

use crate::{error_name, fs_delete, fs_list, fs_read, fs_write, info, sys_info};
use core::fmt::Write;

/// Écriture bornée dans un tableau d'octets.
pub struct Tampon<'a> {
    b: &'a mut [u8],
    n: usize,
}
impl<'a> Tampon<'a> {
    pub fn new(b: &'a mut [u8]) -> Self {
        Self { b, n: 0 }
    }
    pub fn len(&self) -> usize {
        self.n
    }
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }
    pub fn texte(&self) -> &str {
        core::str::from_utf8(&self.b[..self.n]).unwrap_or("")
    }
}
impl Write for Tampon<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let mut k = s.len().min(self.b.len() - self.n);
        while !s.is_char_boundary(k) {
            k -= 1;
        }
        self.b[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);
        self.n += k;
        Ok(())
    }
}

pub enum Action {
    Continue,
    /// Terminer le programme (le gestionnaire le relance).
    Quit,
    /// Redémarrer la machine.
    Reboot,
}

/// Poignées dont une commande peut avoir besoin.
pub struct Caps {
    pub infos: u64,
    /// Poignée « fichiers », si le programme en a une.
    pub fichiers: Option<u64>,
}

pub fn help(out: &mut dyn Write) {
    let _ = out.write_str(
        "Commandes :\n\
         \x20 aide         cette liste\n\
         \x20 version      version du système\n\
         \x20 mem          mémoire physique\n\
         \x20 cpu          processeur et cœurs\n\
         \x20 taches       programmes en cours\n\
         \x20 services     services et relances\n\
         \x20 disque       disque SATA\n\
         \x20 reseau       carte réseau\n\
         \x20 temps        temps depuis le démarrage\n\
         \x20 echo TEXTE   répète le texte\n\
         \x20 fichiers     liste les fichiers (RFS)\n\
         \x20 lire NOM     affiche un fichier\n\
         \x20 ecrire NOM TEXTE  crée / remplace un fichier\n\
         \x20 supprimer NOM     supprime un fichier\n\
         \x20 effacer      efface l'écran\n\
         \x20 plante       provoque une faute (le noyau tue le programme et le relance)\n\
         \x20 quitter      termine le programme (le gestionnaire le relance)\n\
         \x20 redemarrer   redémarre la machine\n",
    );
}

fn show(out: &mut dyn Write, c: &Caps, what: u64) {
    let mut buf = [0u8; 3000];
    match sys_info(c.infos, what, &mut buf) {
        Ok(t) => {
            let _ = out.write_str(core::str::from_utf8(t).unwrap_or("?"));
        }
        Err(e) => {
            let _ = writeln!(out, "erreur : {}", error_name(e));
        }
    }
}

pub fn run(line: &str, out: &mut dyn Write, c: &Caps) -> Action {
    let (cmd, args) = match line.split_once(' ') {
        Some((a, b)) => (a, b.trim()),
        None => (line, ""),
    };
    match cmd {
        "" => {}
        "aide" | "help" => help(out),
        "version" => {
            let _ = writeln!(out, "R OS v0.1.0 — noyau Rcore (x86_64, UEFI)");
        }
        "mem" => show(out, c, info::MEM),
        "cpu" => show(out, c, info::CPU),
        "taches" => show(out, c, info::TASKS),
        "services" => show(out, c, info::SERVICES),
        "disque" => show(out, c, info::DISK),
        "reseau" => show(out, c, info::NET),
        "temps" => show(out, c, info::UPTIME),
        "echo" => {
            let _ = writeln!(out, "{}", args);
        }
        "fichiers" | "ls" => match c.fichiers {
            Some(f) => {
                let mut buf = [0u8; 3000];
                match fs_list(f, &mut buf) {
                    Ok(t) => {
                        let _ = out.write_str(core::str::from_utf8(t).unwrap_or("?"));
                    }
                    Err(e) => {
                        let _ = writeln!(out, "erreur : {}", error_name(e));
                    }
                }
            }
            None => {
                let _ = writeln!(out, "pas de poignée « fichiers » pour ce programme");
            }
        },
        "lire" | "cat" => match c.fichiers {
            Some(f) => {
                let mut buf = [0u8; 2048];
                match fs_read(f, args, &mut buf) {
                    Ok(t) => {
                        let _ = out.write_str(core::str::from_utf8(t).unwrap_or("(contenu non UTF-8)"));
                        if !t.ends_with(b"\n") {
                            let _ = out.write_str("\n");
                        }
                    }
                    Err(e) => {
                        let _ = writeln!(out, "erreur : {}", error_name(e));
                    }
                }
            }
            None => {
                let _ = writeln!(out, "pas de poignée « fichiers » pour ce programme");
            }
        },
        "ecrire" => match (c.fichiers, args.split_once(' ')) {
            (Some(f), Some((nom, texte))) => {
                let r = fs_write(f, nom, texte.as_bytes());
                if r < 0 {
                    let _ = writeln!(out, "erreur : {}", error_name(r));
                } else {
                    let _ = writeln!(out, "« {} » écrit ({} octets)", nom, r);
                }
            }
            (None, _) => {
                let _ = writeln!(out, "pas de poignée « fichiers » pour ce programme");
            }
            _ => {
                let _ = writeln!(out, "usage : ecrire NOM TEXTE");
            }
        },
        "supprimer" | "rm" => match c.fichiers {
            Some(f) => {
                let r = fs_delete(f, args);
                if r < 0 {
                    let _ = writeln!(out, "erreur : {}", error_name(r));
                } else {
                    let _ = writeln!(out, "« {} » supprimé", args);
                }
            }
            None => {
                let _ = writeln!(out, "pas de poignée « fichiers » pour ce programme");
            }
        },
        "effacer" | "clear" => {
            let _ = out.write_str("\x0c");
        }
        "plante" => {
            let _ = writeln!(out, "Lecture de la mémoire du noyau…");
            let v = unsafe { core::ptr::read_volatile(0xffff_ffff_8000_0000u64 as *const u64) };
            let _ = writeln!(out, "(impossible : {:#x})", v);
        }
        "quitter" | "exit" => return Action::Quit,
        "redemarrer" | "reboot" => return Action::Reboot,
        _ => {
            let _ = writeln!(out, "commande inconnue : « {} » (tapez aide)", cmd);
        }
    }
    Action::Continue
}
