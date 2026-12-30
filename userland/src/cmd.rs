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
        "Commands:\n\
         \x20 help         this list\n\
         \x20 version      system version\n\
         \x20 mem          physical memory\n\
         \x20 cpu          processor and cores\n\
         \x20 tasks        running programs\n\
         \x20 services     services and restarts\n\
         \x20 disk         SATA disk\n\
         \x20 net          network interface\n\
         \x20 uptime       time since boot\n\
         \x20 echo TEXT    print text\n\
         \x20 ls           list files (RFS)\n\
         \x20 cat NAME     display a file\n\
         \x20 write NAME TEXT   create / overwrite a file\n\
         \x20 rm NAME      delete a file\n\
         \x20 clear        clear screen\n\
         \x20 crash        trigger a fault (kernel kills and restarts the task)\n\
         \x20 exit         terminate program (manager restarts it)\n\
         \x20 reboot       reboot machine\n",
    );
}

fn show(out: &mut dyn Write, c: &Caps, what: u64) {
    let mut buf = [0u8; 3000];
    match sys_info(c.infos, what, &mut buf) {
        Ok(t) => {
            let _ = out.write_str(core::str::from_utf8(t).unwrap_or("?"));
        }
        Err(e) => {
            let _ = writeln!(out, "error: {}", error_name(e));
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
        "help" | "aide" => help(out),
        "version" => {
            let _ = writeln!(out, "R OS v0.1.0 — Rcore kernel (x86_64, UEFI)");
        }
        "mem" => show(out, c, info::MEM),
        "cpu" => show(out, c, info::CPU),
        "tasks" | "taches" => show(out, c, info::TASKS),
        "services" => show(out, c, info::SERVICES),
        "disk" | "disque" => show(out, c, info::DISK),
        "net" | "reseau" => show(out, c, info::NET),
        "uptime" | "temps" => show(out, c, info::UPTIME),
        "echo" => {
            let _ = writeln!(out, "{}", args);
        }
        "ls" | "fichiers" => match c.fichiers {
            Some(f) => {
                let mut buf = [0u8; 3000];
                match fs_list(f, &mut buf) {
                    Ok(t) => {
                        let _ = out.write_str(core::str::from_utf8(t).unwrap_or("?"));
                    }
                    Err(e) => {
                        let _ = writeln!(out, "error: {}", error_name(e));
                    }
                }
            }
            None => {
                let _ = writeln!(out, "no \"files\" capability for this program");
            }
        },
        "cat" | "lire" => match c.fichiers {
            Some(f) => {
                let mut buf = [0u8; 2048];
                match fs_read(f, args, &mut buf) {
                    Ok(t) => {
                        let _ = out.write_str(core::str::from_utf8(t).unwrap_or("(non UTF-8 content)"));
                        if !t.ends_with(b"\n") {
                            let _ = out.write_str("\n");
                        }
                    }
                    Err(e) => {
                        let _ = writeln!(out, "error: {}", error_name(e));
                    }
                }
            }
            None => {
                let _ = writeln!(out, "no \"files\" capability for this program");
            }
        },
        "write" | "ecrire" => match (c.fichiers, args.split_once(' ')) {
            (Some(f), Some((nom, texte))) => {
                let r = fs_write(f, nom, texte.as_bytes());
                if r < 0 {
                    let _ = writeln!(out, "error: {}", error_name(r));
                } else {
                    let _ = writeln!(out, "\"{}\" written ({} bytes)", nom, r);
                }
            }
            (None, _) => {
                let _ = writeln!(out, "no \"files\" capability for this program");
            }
            _ => {
                let _ = writeln!(out, "usage: write NAME TEXT");
            }
        },
        "rm" | "supprimer" => match c.fichiers {
            Some(f) => {
                let r = fs_delete(f, args);
                if r < 0 {
                    let _ = writeln!(out, "error: {}", error_name(r));
                } else {
                    let _ = writeln!(out, "\"{}\" deleted", args);
                }
            }
            None => {
                let _ = writeln!(out, "no \"files\" capability for this program");
            }
        },
        "clear" | "effacer" => {
            let _ = out.write_str("\x0c");
        }
        "crash" | "plante" => {
            let _ = writeln!(out, "Reading kernel memory...");
            let v = unsafe { core::ptr::read_volatile(0xffff_ffff_8000_0000u64 as *const u64) };
            let _ = writeln!(out, "(impossible: {:#x})", v);
        }
        "exit" | "quitter" => return Action::Quit,
        "reboot" | "redemarrer" => return Action::Reboot,
        _ => {
            let _ = writeln!(out, "unknown command: \"{}\" (type help)", cmd);
        }
    }
    Action::Continue
}
