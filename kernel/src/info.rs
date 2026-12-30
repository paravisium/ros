//! Textes d'information système (appel SYS_INFO, poignée « infos »).

use crate::sched::{self, TASKS};
use crate::sync::SpinLock;
use crate::{cpu, net, pmm, services, smp};
use core::fmt::Write;
use core::sync::atomic::Ordering;

pub const MEM: u64 = 0;
pub const CPU: u64 = 1;
pub const TASKS_: u64 = 2;
pub const DISK: u64 = 3;
pub const NET: u64 = 4;
pub const UPTIME: u64 = 5;
pub const SERVICES: u64 = 6;
pub const HEURE: u64 = 7;
/// Une ligne par tâche : « n° µs_processeur Kio nom » ; en tête « t µs_depuis_démarrage ».
pub const PROCESSUS: u64 = 8;

/// Description du disque, renseignée par la phase 4.
pub static DISK_INFO: SpinLock<Option<([u8; 40], u64, u64, u64)>> = SpinLock::new(None);

/// Tampon d'écriture borné.
pub struct Buf<'a> {
    pub data: &'a mut [u8],
    pub len: usize,
}
impl Write for Buf<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let n = s.len().min(self.data.len() - self.len);
        self.data[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

pub fn render(what: u64, out: &mut Buf) -> bool {
    let mhz = cpu::TSC_MHZ.load(Ordering::Relaxed).max(1);
    match what {
        MEM => {
            let (free, total) = pmm::stats();
            let _ = writeln!(
                out,
                "Mémoire physique : {} Mio libres sur {} Mio ({} pages de 4 Kio)",
                free * 4 / 1024,
                total * 4 / 1024,
                total
            );
        }
        CPU => {
            let c = cpu::CpuInfo::detect_brand();
            let n = smp::CPU_COUNT.load(Ordering::Relaxed) as usize;
            let _ = writeln!(out, "Processeur : {} — {} cœurs, TSC {} MHz", c.brand(), n, mhz);
            for c in &smp::CPUS[..n] {
                let t = c.ticks.load(Ordering::Relaxed);
                let _ = writeln!(
                    out,
                    "  cœur {} (x2APIC {}) : {} ticks, tâche courante n°{}",
                    c.index.load(Ordering::Relaxed),
                    c.lapic.load(Ordering::Relaxed),
                    t,
                    c.current.load(Ordering::Relaxed)
                );
            }
        }
        TASKS_ => {
            let _ = writeln!(out, "  n°  cœur  état       nom");
            for (i, t) in TASKS.iter().enumerate() {
                let st = t.state.load(Ordering::Relaxed);
                if st == sched::FREE {
                    continue;
                }
                let etat = match st {
                    sched::READY => "prête",
                    sched::RUNNING => "en cours",
                    sched::BLOCKED => "en attente",
                    sched::DEAD => "terminée",
                    _ => "?",
                };
                let kind = if t.cr3.load(Ordering::Relaxed) != 0 { "utilisateur" } else { "noyau" };
                let _ = writeln!(
                    out,
                    "  {:>2}  {:>4}  {:<10} {} ({})",
                    i,
                    t.cpu.load(Ordering::Relaxed),
                    etat,
                    sched::name(i),
                    kind
                );
            }
        }
        PROCESSUS => {
            let mhz = cpu::TSC_MHZ.load(Ordering::Relaxed).max(1);
            let _ = writeln!(out, "t {}", cpu::now_us());
            for (i, t) in TASKS.iter().enumerate() {
                let st = t.state.load(Ordering::Relaxed);
                if st == sched::FREE || st == sched::DEAD {
                    continue;
                }
                let us = t.cpu_tsc.load(Ordering::Relaxed) / mhz;
                let utilisateur = t.cr3.load(Ordering::Relaxed) != 0;
                // tas + pile utilisateur (256 Kio) ; pile noyau 16 Kio
                let kio = if utilisateur { crate::syscall::pages_tas(i) * 4 + 256 + 16 } else { 16 };
                let _ = writeln!(out, "{} {} {} {} {}", i, us, kio, if utilisateur { 'u' } else { 'k' }, sched::name(i));
            }
        }
        DISK => match *DISK_INFO.lock() {
            Some((model, sectors, mbps, lat)) => {
                let m = core::str::from_utf8(&model).unwrap_or("?").trim();
                let _ = writeln!(out, "Disque SATA : « {} », {} Gio (lecture seule)", m, sectors * 512 >> 30);
                let _ = writeln!(out, "  mesuré au démarrage : {} Mo/s séquentiel, {} µs par lecture 4 Kio", mbps, lat);
            }
            None => {
                let _ = writeln!(out, "Aucun disque SATA.");
            }
        },
        NET => net::describe(out),
        UPTIME => {
            let s = cpu::now_us() / 1_000_000;
            let _ = writeln!(out, "Démarré depuis {} min {} s (compteur du processeur)", s / 60, s % 60);
        }
        SERVICES => services::describe(out),
        HEURE => {
            let (j, jour, mois, h, m) = heure_locale();
            const JOURS: [&str; 7] = ["dim.", "lun.", "mar.", "mer.", "jeu.", "ven.", "sam."];
            const MOIS: [&str; 12] = ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."];
            let _ = write!(out, "{} {} {} {:02}:{:02}", JOURS[j as usize], jour, MOIS[(mois - 1) as usize % 12], h, m);
        }
        _ => return false,
    }
    true
}

// ---- Horloge matérielle (RTC CMOS, en UTC sur cette machine) ------------------

fn cmos(reg: u8) -> u8 {
    unsafe {
        crate::arch::outb(0x70, reg);
        crate::arch::inb(0x71)
    }
}

/// Lecture de la RTC : (année, mois, jour, heure, minute) en UTC.
fn rtc_utc() -> (i64, i64, i64, i64, i64) {
    let lire = || {
        while cmos(0x0A) & 0x80 != 0 {} // mise à jour en cours
        [cmos(0x09), cmos(0x08), cmos(0x07), cmos(0x04), cmos(0x02)]
    };
    let mut v = lire();
    loop {
        let w = lire();
        if w == v {
            break;
        }
        v = w;
    }
    let b = cmos(0x0B);
    let bin = |x: u8| if b & 0x04 != 0 { x as i64 } else { ((x >> 4) * 10 + (x & 0x0F)) as i64 };
    let mut heure = bin(v[3] & 0x7F);
    if b & 0x02 == 0 && v[3] & 0x80 != 0 {
        heure = (heure % 12) + 12; // format 12 h, après-midi
    }
    (2000 + bin(v[0]), bin(v[1]), bin(v[2]), heure, bin(v[4]))
}

/// Jour de la semaine (0 = dimanche), algorithme de Sakamoto.
fn jour_semaine(a: i64, m: i64, j: i64) -> i64 {
    const T: [i64; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let a = if m < 3 { a - 1 } else { a };
    (a + a / 4 - a / 100 + a / 400 + T[(m - 1) as usize] + j) % 7
}

fn jours_mois(a: i64, m: i64) -> i64 {
    match m {
        2 if (a % 4 == 0 && a % 100 != 0) || a % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Dernier dimanche du mois.
fn dernier_dimanche(a: i64, m: i64) -> i64 {
    let d = jours_mois(a, m);
    d - jour_semaine(a, m, d)
}

/// Heure de Paris : UTC+1, UTC+2 du dernier dimanche de mars au dernier dimanche d'octobre (1 h UTC).
pub fn heure_locale() -> (i64, i64, i64, i64, i64) {
    let (a, m, j, h, mi) = rtc_utc();
    let ete = {
        let (dm, do_) = (dernier_dimanche(a, 3), dernier_dimanche(a, 10));
        let avant = |mm: i64, jj: i64, hh: i64| (m, j, h) < (mm, jj, hh);
        !avant(3, dm, 1) && avant(10, do_, 1)
    };
    let (mut a2, mut m2, mut j2, mut h2) = (a, m, j, h + if ete { 2 } else { 1 });
    if h2 >= 24 {
        h2 -= 24;
        j2 += 1;
        if j2 > jours_mois(a2, m2) {
            j2 = 1;
            m2 += 1;
            if m2 > 12 {
                m2 = 1;
                a2 += 1;
            }
        }
    }
    (jour_semaine(a2, m2, j2), j2, m2, h2, mi)
}

/// Secondes écoulées depuis le 1er janvier 1970 (UTC), d'après la RTC.
pub fn temps_unix() -> i64 {
    let (a, m, j, h, mi) = rtc_utc();
    let mut jours = 0i64;
    for an in 1970..a {
        jours += if (an % 4 == 0 && an % 100 != 0) || an % 400 == 0 { 366 } else { 365 };
    }
    for mm in 1..m {
        jours += jours_mois(a, mm);
    }
    jours += j - 1;
    // secondes : lecture rapide du registre 0 (BCD ou binaire)
    let b = cmos(0x0B);
    let s = cmos(0x00);
    let s = if b & 0x04 != 0 { s as i64 } else { ((s >> 4) * 10 + (s & 0x0F)) as i64 };
    jours * 86400 + h * 3600 + mi * 60 + s
}
