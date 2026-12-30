//! Application « Système » : moniteur rafraîchi chaque seconde.
//! Charge de chaque cœur, mémoire, et pour chaque programme son temps
//! processeur et sa mémoire.
//! Poignées : 0 = zone de fenêtre, 1 = infos système (lecture seule).

#![no_std]
#![no_main]
#![allow(non_snake_case)]

use core::fmt::Write;
use ros_user::cmd::Tampon;
use ros_user::fenetre::{Fenetre, EV_FERMER, EV_TAILLE};
use ros_user::police::{PETIT, UI, UI_GRAS};
use ros_user::{self as sys, info};

const ZONE: u64 = 0;
const INFOS: u64 = 1;
const L_INIT: i32 = 660;
const H_INIT: i32 = 680;

const CORPS: u32 = 0x1C1C1E;
const CARTE: u32 = 0x2C2C2E;
const CASE: u32 = 0x3A3A3C;
const TEXTE: u32 = 0xF2F2F7;
const DOUX: u32 = 0x8E8E93;
const BLEU: u32 = 0x0A84FF;
const VERT: u32 = 0x30D158;
const ORANGE: u32 = 0xFF9F0A;
const ROUGE: u32 = 0xFF453A;

const MAX: usize = 64;

/// Premier nombre qui suit `cle` dans `t`.
fn nombre_apres(t: &str, cle: &str) -> Option<u64> {
    let i = t.find(cle)? + cle.len();
    let s = t[i..].trim_start();
    let fin = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    s[..fin].parse().ok()
}

fn carte(f: &mut Fenetre, x: i32, y: i32, w: i32, h: i32, titre: &str) {
    let t = &mut f.toile;
    t.rect_arrondi(x, y, w, h, 12, CARTE, 255);
    t.ecrire(x + 16, y + 26, titre, DOUX, &PETIT, w - 32);
}

fn jauge(f: &mut Fenetre, x: i32, y: i32, w: i32, h: i32, frac_1000: i32, c: u32) {
    let t = &mut f.toile;
    t.rect_arrondi(x, y, w, h, h / 2, CASE, 255);
    if frac_1000 > 0 {
        let l = (w * frac_1000.min(1000) / 1000).clamp(h, w);
        t.rect_arrondi(x, y, l, h, h / 2, c, 255);
    }
}

fn couleur_charge(p: i32) -> u32 {
    if p > 800 { ROUGE } else if p > 500 { ORANGE } else { VERT }
}

/// Écrit « 12,3 % » (p en millièmes).
fn pourcent(w: &mut Tampon, p: i32) {
    let _ = write!(w, "{},{} %", p / 10, p % 10);
}

fn memoire(w: &mut Tampon, kio: u64) {
    if kio >= 10 * 1024 {
        let _ = write!(w, "{} Mio", kio / 1024);
    } else if kio >= 1024 {
        let _ = write!(w, "{},{} Mio", kio / 1024, (kio % 1024) * 10 / 1024);
    } else {
        let _ = write!(w, "{} Kio", kio);
    }
}

struct Ligne<'a> {
    nom: &'a str,
    charge: i32, // millièmes d'un cœur
    kio: u64,
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let Some(mut f) = Fenetre::ouvrir(ZONE, "Système", L_INIT as u32, H_INIT as u32) else { sys::exit(1) };
    let mut buf = [0u8; 3000];
    let mut proc_buf = [0u8; 3000];
    let mut prec_us = [0u64; MAX];
    let mut prec_t = 0u64;
    loop {
        let (L, H) = (f.toile.w, f.toile.h);
        f.toile.rect(0, 0, L, H, CORPS);

        // --- temps processeur par tâche (écart depuis la mesure précédente)
        let mut charge = [0i32; MAX];
        let mut kio = [0u64; MAX];
        let mut noms: [&str; MAX] = [""; MAX];
        let mut utilisateur = [false; MAX];
        let mut coeur_idle = [-1i32; MAX];
        let mut n_idle = 0;
        let proc_txt = match sys::sys_info(INFOS, info::PROCESSUS, &mut proc_buf) {
            Ok(p) => core::str::from_utf8(p).unwrap_or(""),
            Err(_) => "",
        };
        let mut t_us = 0u64;
        for l in proc_txt.lines() {
            let mut it = l.splitn(5, ' ');
            let a = it.next().unwrap_or("");
            if a == "t" {
                t_us = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                continue;
            }
            let (Ok(id), Some(us), Some(k), Some(genre), Some(nom)) =
                (a.parse::<usize>(), it.next().and_then(|x| x.parse::<u64>().ok()), it.next().and_then(|x| x.parse::<u64>().ok()), it.next(), it.next())
            else {
                continue;
            };
            if id >= MAX {
                continue;
            }
            let dt = t_us.saturating_sub(prec_t).max(1);
            if prec_t != 0 && us >= prec_us[id] {
                charge[id] = ((us - prec_us[id]) * 1000 / dt).min(1000) as i32;
            }
            prec_us[id] = us;
            kio[id] = k;
            noms[id] = nom;
            utilisateur[id] = genre == "u";
            if nom.starts_with("idle") {
                coeur_idle[n_idle] = id as i32;
                n_idle += 1;
            }
        }
        let premiere = prec_t == 0;
        prec_t = t_us;

        // --- Processeur
        carte(&mut f, 16, 16, L - 32, 150, "PROCESSEUR");
        if let Ok(cpu) = sys::sys_info(INFOS, info::CPU, &mut buf) {
            let s = core::str::from_utf8(cpu).unwrap_or("");
            if let Some(l0) = s.lines().next() {
                f.toile.ecrire(32, 70, l0.trim_start_matches("Processeur : "), TEXTE, &UI_GRAS, L - 64);
            }
        }
        let nc = n_idle.clamp(1, 8);
        let bw = ((L - 64) - 12 * (nc as i32 - 1)) / nc as i32;
        let mut total = 0;
        for k in 0..nc {
            let x = 32 + k as i32 * (bw + 12);
            let p = if coeur_idle[k] >= 0 && !premiere { 1000 - charge[coeur_idle[k] as usize] } else { 0 };
            total += p;
            f.toile.rect_arrondi(x, 88, bw, 62, 10, CASE, 255);
            let mut n = [0u8; 32];
            let mut w = Tampon::new(&mut n);
            let _ = write!(w, "Cœur {}", k);
            f.toile.ecrire(x + 12, 110, w.texte(), DOUX, &PETIT, bw - 24);
            let mut n2 = [0u8; 32];
            let mut w2 = Tampon::new(&mut n2);
            pourcent(&mut w2, p);
            f.toile.ecrire(x + 12, 132, w2.texte(), TEXTE, &UI_GRAS, bw - 24);
            jauge(&mut f, x + 12, 139, bw - 24, 4, p, couleur_charge(p));
        }
        let _ = total;

        // --- Mémoire
        carte(&mut f, 16, 178, L - 32, 96, "MÉMOIRE");
        if let Ok(m) = sys::sys_info(INFOS, info::MEM, &mut buf) {
            let s = core::str::from_utf8(m).unwrap_or("");
            if let (Some(libre), Some(total)) = (nombre_apres(s, ":"), nombre_apres(s, "sur")) {
                let util = total.saturating_sub(libre);
                let mut n = [0u8; 96];
                let mut w = Tampon::new(&mut n);
                let _ = write!(w, "{} Mio utilisés sur {} Mio", util, total);
                f.toile.ecrire(32, 228, w.texte(), TEXTE, &UI_GRAS, L - 64);
                jauge(&mut f, 32, 244, L - 64, 8, (util * 1000 / total.max(1)) as i32, BLEU);
            }
        }

        // --- Programmes
        let y0 = 286;
        carte(&mut f, 16, y0, L - 32, H - y0 - 16, "PROGRAMMES");
        let (cx_cpu, cx_mem) = (L - 300, L - 130);
        f.toile.ecrire(cx_cpu, y0 + 26, "PROCESSEUR", DOUX, &PETIT, 120);
        f.toile.ecrire(cx_mem, y0 + 26, "MÉMOIRE", DOUX, &PETIT, 100);
        let mut lignes: [Option<Ligne>; MAX + 1] = [const { None }; MAX + 1];
        let mut nl = 0;
        let (mut noyau_c, mut noyau_k) = (0, 0u64);
        for id in 0..MAX {
            if noms[id].is_empty() {
                continue;
            }
            if utilisateur[id] {
                lignes[nl] = Some(Ligne { nom: noms[id], charge: charge[id], kio: kio[id] });
                nl += 1;
            } else if !noms[id].starts_with("idle") {
                noyau_c += charge[id];
                noyau_k += kio[id];
            }
        }
        lignes[nl] = Some(Ligne { nom: "noyau (pilotes, réseau)", charge: noyau_c, kio: noyau_k });
        nl += 1;
        // tri : processeur décroissant, puis mémoire
        for i in 1..nl {
            let mut j = i;
            while j > 0 {
                let (a, b) = (lignes[j - 1].as_ref().unwrap(), lignes[j].as_ref().unwrap());
                if (b.charge, b.kio) > (a.charge, a.kio) {
                    lignes.swap(j - 1, j);
                    j -= 1;
                } else {
                    break;
                }
            }
        }
        let mut y = y0 + 52;
        for l in lignes[..nl].iter().flatten() {
            if y > H - 30 {
                break;
            }
            f.toile.ecrire(32, y + 16, l.nom, TEXTE, &UI, cx_cpu - 48);
            let mut n = [0u8; 32];
            let mut w = Tampon::new(&mut n);
            pourcent(&mut w, l.charge);
            f.toile.ecrire(cx_cpu, y + 16, w.texte(), TEXTE, &UI, 70);
            jauge(&mut f, cx_cpu + 72, y + 8, 70, 6, l.charge, couleur_charge(l.charge));
            let mut n2 = [0u8; 32];
            let mut w2 = Tampon::new(&mut n2);
            memoire(&mut w2, l.kio);
            f.toile.ecrire(cx_mem, y + 16, w2.texte(), TEXTE, &UI, 110);
            f.toile.rect(32, y + 25, L - 64, 1, CASE);
            y += 30;
        }
        f.presenter();
        'attente: for _ in 0..10 {
            while let Some(e) = f.evenement() {
                if e.kind == EV_FERMER {
                    sys::exit(0);
                }
                if e.kind == EV_TAILLE && f.redimensionner(e.dx, e.dy) {
                    break 'attente;
                }
            }
            sys::sleep_ms(100);
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    sys::exit(101)
}
