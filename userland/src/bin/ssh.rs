//! Service SSH (port 22) : session chiffrée vers le terminal du système.
//!
//! Poignées : 0 = port TCP 22, 1 = clé secrète (pour dériver la clé d'hôte),
//! 2 = infos système, 3 = redémarrage, 4 = fichiers, 5 = écran (journal).
//! 6 = image de l'écran (lecture), 7 = injection clavier/souris (bureau à distance).
//! Seules les clés publiques ed25519 listées à la compilation peuvent se connecter.

#![no_std]
#![no_main]

use core::fmt::Write;
use ros_user::cmd::{self, Action};
use ros_user::ssh::{self, Config, Io, Shell, Tampons};
use ros_user::{self as sys, print, syscall};

const TCP: u64 = 0;
const SECRET: u64 = 1;
const INFOS: u64 = 2;
const ALIM: u64 = 3;
const FICHIERS: u64 = 4;
const ECRAN: u64 = 5;
const IMAGE: u64 = 6;
const ENTREES: u64 = 7;
const SYS_INPUT_INJECT: u64 = 30;

const SYS_TCP_ACCEPT: u64 = 23;
const SYS_TCP_RECV: u64 = 24;
const SYS_TCP_SEND: u64 = 25;
const SYS_TCP_CLOSE: u64 = 26;

/// Clés autorisées (format authorized_keys), fixées à la compilation.
const AUTORISEES: &str = include_str!("../../../secrets/authorized_keys");

/// Connexion TCP courante (numéro de génération donné par ACCEPT).
struct Flux(u64);
impl Io for Flux {
    fn recv(&mut self, b: &mut [u8]) -> usize {
        let r = syscall(SYS_TCP_RECV, TCP, self.0, b.as_mut_ptr() as u64, b.len() as u64);
        if r < 0 { 0 } else { r as usize }
    }
    fn send(&mut self, d: &[u8]) -> bool {
        syscall(SYS_TCP_SEND, TCP, self.0, d.as_ptr() as u64, d.len() as u64) >= 0
    }
    fn recv_delai(&mut self, b: &mut [u8], ms: u32) -> Option<usize> {
        let l = (b.len().min(4096) as u64) | ((ms.max(1) as u64) << 32);
        let r = syscall(SYS_TCP_RECV, TCP, self.0, b.as_mut_ptr() as u64, l);
        if r == -11 {
            None
        } else if r < 0 {
            Some(0)
        } else {
            Some(r as usize)
        }
    }
}

struct Injection;
impl ros_user::rfb::Injecteur for Injection {
    fn injecter(&mut self, kind: u32, a: u32, x: i32, y: i32) {
        let xy = (x as u32 as u64) | ((y as u32 as u64) << 32);
        syscall(SYS_INPUT_INJECT, ENTREES, kind as u64, a as u64, xy);
    }
}

/// Bureau à distance : tampons alloués à la première ouverture, puis réutilisés.
struct Vnc {
    rfb: Option<ros_user::rfb::Rfb>,
    zone: *const u8,
    prec: *mut u32,
    file: *mut u8,
}
const FILE_VNC: usize = 20 << 20;
static mut VNC: Vnc = Vnc { rfb: None, zone: core::ptr::null(), prec: core::ptr::null_mut(), file: core::ptr::null_mut() };

fn vnc() -> &'static mut Vnc {
    unsafe { &mut *core::ptr::addr_of_mut!(VNC) }
}

struct Coquille;
impl Shell for Coquille {
    fn exec(&mut self, ligne: &str, out: &mut dyn Write) -> Action {
        if !ligne.is_empty() {
            print!(ECRAN, "[ssh] commande : « {} »\n", ligne);
        }
        cmd::run(ligne, out, &cmd::Caps { infos: INFOS, fichiers: Some(FICHIERS) })
    }
    fn journal(&mut self, m: &str) {
        print!(ECRAN, "{}\n", m);
    }
    fn vnc_ouvrir(&mut self) -> bool {
        let v = vnc();
        if v.zone.is_null() {
            let Some((base, _)) = ros_user::fenetre::projeter(IMAGE) else { return false };
            let e = base as *const u32;
            let (w, h) = unsafe { (e.add(1).read_volatile() as usize, e.add(2).read_volatile() as usize) };
            if w == 0 || h == 0 {
                return false;
            }
            let (Some(p), Some(f)) = (sys::mem_alloc(w * h * 4), sys::mem_alloc(FILE_VNC)) else { return false };
            v.zone = base;
            v.prec = p as *mut u32;
            v.file = f;
        }
        v.rfb = unsafe { ros_user::rfb::Rfb::nouveau(v.zone, v.prec, v.file, FILE_VNC) };
        v.rfb.is_some()
    }
    fn vnc_recevoir(&mut self, d: &[u8]) {
        if let Some(r) = vnc().rfb.as_mut() {
            r.recevoir(d, &mut Injection);
        }
    }
    fn vnc_sortie(&mut self, out: &mut [u8]) -> usize {
        vnc().rfb.as_mut().map_or(0, |r| r.sortie(out))
    }
    fn vnc_fermer(&mut self) {
        vnc().rfb = None;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut secret = [0u8; 32];
    if sys::secret(SECRET, &mut secret) < 0 {
        print!(ECRAN, "[ssh] pas de clé secrète : service arrêté\n");
        sys::exit(1);
    }
    // Clé d'hôte stable d'un démarrage à l'autre, dérivée de la clé secrète.
    let mut h = ros_user::crypto::Sha256::new();
    h.update(&secret);
    h.update(b"ssh-host-key");
    let graine = h.finish();

    let mut cles = [[0u8; 32]; 8];
    let mut n = 0;
    for l in AUTORISEES.lines() {
        if let Some(k) = ssh::lire_authorized_key(l) {
            if n < cles.len() {
                cles[n] = k;
                n += 1;
            }
        }
    }
    let Some(mem) = sys::mem_alloc(core::mem::size_of::<Tampons>()) else { sys::exit(2) };
    let t = unsafe { &mut *(mem as *mut Tampons) };
    let cfg = Config { graine_hote: graine, cles_autorisees: &cles[..n], alea: sys::random_u64 };
    print!(ECRAN, "[ssh] à l'écoute sur le port 22 ({} clé(s) autorisée(s), authentification par clé uniquement)\n", n);

    let mut generation = 0u64;
    loop {
        generation = syscall(SYS_TCP_ACCEPT, TCP, generation, 0, 0) as u64;
        let r = ssh::session(&mut Flux(generation), t, &cfg, &mut Coquille);
        syscall(SYS_TCP_CLOSE, TCP, generation, 0, 0);
        vnc().rfb = None;
        match r {
            Ok(Action::Reboot) => {
                sys::sleep_ms(300);
                sys::reboot(ALIM);
            }
            Ok(_) => print!(ECRAN, "[ssh] session terminée\n"),
            Err(e) => print!(ECRAN, "[ssh] session interrompue : {}\n", e),
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    print!(ECRAN, "[ssh] panique\n");
    sys::exit(101)
}
