//! Application « Terminal » du bureau : programme isolé qui dessine dans sa
//! propre zone partagée. Poignées : 0 = zone de fenêtre, 1 = infos système,
//! 2 = redémarrage. Il ne voit ni l'écran, ni les autres fenêtres, ni le clavier
//! quand il n'a pas le focus.

#![no_std]
#![no_main]
#![allow(non_snake_case)]

use core::fmt::Write;
use ros_user::police::MONO;
use ros_user::fenetre::{Fenetre, EV_FERMER, EV_TAILLE};
use ros_user::{self as sys, cmd, EV_KEY};

const ZONE: u64 = 0;
const INFOS: u64 = 1;
const ALIM: u64 = 2;

const L_INIT: i32 = 860;
const H_INIT: i32 = 540;
const LH: i32 = 20; // hauteur de ligne
const LIGNES: usize = 200;
const COLS: usize = 200;

const CORPS: u32 = 0x1C1C1E;
const TEXTE: u32 = 0xF2F2F7;
const ACCENT: u32 = 0x30D158;
const INVITE: &str = "ros ❯ ";

struct Terminal {
    lignes: [[u8; COLS * 2]; LIGNES],
    longueurs: [usize; LIGNES],
    debut: usize,
    nb: usize,
    saisie: [u8; COLS],
    saisie_len: usize,
}

impl Terminal {
    fn ajouter(&mut self, s: &str) {
        let i = (self.debut + self.nb) % LIGNES;
        let mut n = s.len().min(COLS * 2);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.lignes[i][..n].copy_from_slice(&s.as_bytes()[..n]);
        self.longueurs[i] = n;
        if self.nb < LIGNES {
            self.nb += 1;
        } else {
            self.debut = (self.debut + 1) % LIGNES;
        }
    }
    fn ecrire(&mut self, t: &str) {
        let t = t.strip_suffix('\n').unwrap_or(t);
        for l in t.split('\n') {
            if l.contains('\x0c') {
                self.nb = 0;
            } else {
                self.ajouter(l);
            }
        }
    }
    fn ligne(&self, k: usize) -> &str {
        let i = (self.debut + k) % LIGNES;
        core::str::from_utf8(&self.lignes[i][..self.longueurs[i]]).unwrap_or("?")
    }
}

struct Sortie {
    data: [u8; 4096],
    len: usize,
}
impl Write for Sortie {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let n = s.len().min(self.data.len() - self.len);
        self.data[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

fn dessiner(f: &mut Fenetre, t: &Terminal) {
    let focus = f.a_le_focus();
    let tl = &mut f.toile;
    let (L, H) = (tl.w, tl.h);
    tl.rect(0, 0, L, H, CORPS);
    let rangs = ((H - 24) / LH) as usize;
    let visibles = rangs.saturating_sub(1);
    let premier = t.nb.saturating_sub(visibles);
    for k in premier..t.nb {
        let l = t.ligne(k);
        let y = 26 + (k - premier) as i32 * LH;
        if let Some(cmd) = l.strip_prefix("ros> ") {
            let w = tl.ecrire(14, y, INVITE, ACCENT, &MONO, L - 28);
            tl.ecrire(14 + w, y, cmd, TEXTE, &MONO, L - 28 - w);
        } else {
            tl.ecrire(14, y, l, TEXTE, &MONO, L - 28);
        }
    }
    let y = 26 + (t.nb - premier) as i32 * LH;
    let wx = tl.ecrire(14, y, INVITE, ACCENT, &MONO, L - 28);
    let s = core::str::from_utf8(&t.saisie[..t.saisie_len]).unwrap_or("");
    let wy = tl.ecrire(14 + wx, y, s, TEXTE, &MONO, L - 28 - wx);
    if focus {
        tl.rect_arrondi(14 + wx + wy + 1, y - 14, 9, 18, 2, ACCENT, 200);
    } else {
        tl.cadre(14 + wx + wy + 1, y - 14, 9, 18, 0x636366);
    }
    f.presenter();
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let Some(mut f) = Fenetre::ouvrir(ZONE, "Terminal", L_INIT as u32, H_INIT as u32) else { sys::exit(1) };
    let Some(mem) = sys::mem_alloc(core::mem::size_of::<Terminal>()) else { sys::exit(2) };
    let t = unsafe { &mut *(mem as *mut Terminal) };
    t.ecrire("Bienvenue dans R OS.\nCe terminal est un programme isolé : 3 poignées\n(sa fenêtre, infos système, redémarrage).\nTapez « aide » pour la liste des commandes.\n");
    dessiner(&mut f, t);
    let mut focus = f.a_le_focus();
    loop {
        let mut change = f.a_le_focus() != focus;
        focus = f.a_le_focus();
        while let Some(e) = f.evenement() {
            if e.kind == EV_FERMER {
                sys::exit(0);
            }
            if e.kind == EV_TAILLE {
                change |= f.redimensionner(e.dx, e.dy);
                continue;
            }
            if e.kind != EV_KEY {
                continue;
            }
            let Some(c) = char::from_u32(e.a) else { continue };
            change = true;
            match c {
                '\n' => {
                    let n = t.saisie_len;
                    let mut ligne = [0u8; COLS];
                    ligne[..n].copy_from_slice(&t.saisie[..n]);
                    t.saisie_len = 0;
                    let cmdl = core::str::from_utf8(&ligne[..n]).unwrap_or("").trim();
                    let mut o = Sortie { data: [0; 4096], len: 0 };
                    let _ = write!(o, "ros> {}", cmdl);
                    t.ajouter(core::str::from_utf8(&o.data[..o.len]).unwrap_or(""));
                    let mut out = Sortie { data: [0; 4096], len: 0 };
                    match cmd::run(cmdl, &mut out, &cmd::Caps { infos: INFOS, fichiers: Some(3) }) {
                        cmd::Action::Continue => {}
                        cmd::Action::Quit => sys::exit(0),
                        cmd::Action::Reboot => {
                            sys::reboot(ALIM);
                        }
                    }
                    t.ecrire(core::str::from_utf8(&out.data[..out.len]).unwrap_or(""));
                }
                '\x08' => {
                    if t.saisie_len > 0 {
                        t.saisie_len -= 1;
                        while t.saisie_len > 0 && t.saisie[t.saisie_len] & 0xC0 == 0x80 {
                            t.saisie_len -= 1;
                        }
                    }
                }
                c if !c.is_control() && !('\u{E000}'..='\u{F8FF}').contains(&c) => {
                    let mut b = [0u8; 4];
                    let s = c.encode_utf8(&mut b);
                    if t.saisie_len + s.len() < COLS / 2 {
                        t.saisie[t.saisie_len..t.saisie_len + s.len()].copy_from_slice(s.as_bytes());
                        t.saisie_len += s.len();
                    }
                }
                _ => {}
            }
        }
        if change {
            dessiner(&mut f, t);
        }
        sys::sleep_ms(8);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    sys::exit(101)
}
