//! Gestionnaire de services : lance les programmes utilisateur avec leurs
//! capacités, les surveille et les relance s'ils se terminent ou plantent.

use crate::cap::{Cap, Object, R_READ, R_WRITE};
use core::sync::atomic::AtomicBool;
use crate::info::Buf;
use crate::{kprintln, sched, user};
use core::fmt::Write;
use core::sync::atomic::{AtomicU32, Ordering};

struct Service {
    name: &'static str,
    binary: fn() -> &'static [u8],
    caps: &'static [Cap],
    cpu: usize,
    task: AtomicU32,
    restarts: AtomicU32,
    enabled: AtomicBool,
}

const TERMINAL_CAPS: &[Cap] = &[
    Cap::new(Object::Console, R_WRITE),
    Cap::new(Object::Keyboard, R_READ),
    Cap::new(Object::SysInfo, R_READ),
    Cap::new(Object::Power, R_WRITE),
    Cap::new(Object::Files, R_READ | R_WRITE),
];

pub const REMOTE_PORT: u16 = 5141;

const DISTANT_CAPS: &[Cap] = &[
    Cap::new(Object::Console, R_WRITE),
    Cap::new(Object::NetPort(REMOTE_PORT), R_READ | R_WRITE),
    Cap::new(Object::Secret, R_READ),
    Cap::new(Object::SysInfo, R_READ),
    Cap::new(Object::Power, R_WRITE),
    Cap::new(Object::Files, R_READ | R_WRITE),
];

const BUREAU_CAPS: &[Cap] = &[
    Cap::new(Object::Framebuffer, R_WRITE),
    Cap::new(Object::Input, R_READ),
    Cap::new(Object::SysInfo, R_READ),
    Cap::new(Object::Power, R_WRITE),
    Cap::new(Object::SharedMem(0), R_READ | R_WRITE),
    Cap::new(Object::SharedMem(1), R_READ | R_WRITE),
    Cap::new(Object::SharedMem(2), R_READ | R_WRITE),
    // image composée de l'écran, lue par le bureau à distance (VNC dans SSH)
    Cap::new(Object::SharedMem(ZONE_ECRAN), R_READ | R_WRITE),
    Cap::new(Object::SharedMem(ZONE_NOTES), R_READ | R_WRITE),
    Cap::new(Object::SharedMem(ZONE_CALC), R_READ | R_WRITE),
];

/// Zone partagée contenant l'image de l'écran.
pub const ZONE_ECRAN: u16 = 3;

/// Navigateur : sa fenêtre, le client réseau et la zone d'échange avec le moteur JS.
const NAVIGATEUR_CAPS: &[Cap] = &[
    Cap::new(Object::SharedMem(2), R_READ | R_WRITE),
    Cap::new(Object::NetClient, R_READ | R_WRITE),
    Cap::new(Object::SharedMem(ZONE_JS), R_READ | R_WRITE),
];

/// Zone d'échange navigateur ↔ moteur JavaScript.
pub const ZONE_JS: u16 = 4;
const ZONE_NOTES: u16 = 5;
const ZONE_CALC: u16 = 6;

/// Moteur JavaScript : SA zone d'échange, et strictement rien d'autre
/// (ni réseau, ni fichiers, ni écran, ni entrées, ni informations système).
const MOTEUR_JS_CAPS: &[Cap] = &[Cap::new(Object::SharedMem(ZONE_JS), R_READ | R_WRITE)];

/// Applications graphiques : chacune n'a que SA zone (et ses autres droits).
const FTERMINAL_CAPS: &[Cap] = &[
    Cap::new(Object::SharedMem(0), R_READ | R_WRITE),
    Cap::new(Object::SysInfo, R_READ),
    Cap::new(Object::Power, R_WRITE),
    Cap::new(Object::Files, R_READ | R_WRITE),
];
const MONITEUR_CAPS: &[Cap] = &[Cap::new(Object::SharedMem(1), R_READ | R_WRITE), Cap::new(Object::SysInfo, R_READ)];
const NOTES_CAPS: &[Cap] = &[
    Cap::new(Object::SharedMem(ZONE_NOTES), R_READ | R_WRITE),
    Cap::new(Object::Files, R_READ | R_WRITE),
];
const CALC_CAPS: &[Cap] = &[Cap::new(Object::SharedMem(ZONE_CALC), R_READ | R_WRITE)];

pub const SSH_PORT: u16 = 22;
const SSH_CAPS: &[Cap] = &[
    Cap::new(Object::TcpPort(SSH_PORT), R_READ | R_WRITE),
    Cap::new(Object::Secret, R_READ),
    Cap::new(Object::SysInfo, R_READ),
    Cap::new(Object::Power, R_WRITE),
    Cap::new(Object::Files, R_READ | R_WRITE),
    Cap::new(Object::Console, R_WRITE),
    // bureau à distance : lecture de l'écran, injection clavier/souris (pas de lecture des entrées)
    Cap::new(Object::SharedMem(ZONE_ECRAN), R_READ),
    Cap::new(Object::Input, R_WRITE),
];

static SERVICES: [Service; 10] = [
    Service {
        name: "terminal",
        binary: user::terminal,
        caps: TERMINAL_CAPS,
        cpu: 0,
        task: AtomicU32::new(sched::NONE),
        restarts: AtomicU32::new(0),
        enabled: AtomicBool::new(true),
    },
    Service {
        name: "distant",
        binary: user::distant,
        caps: DISTANT_CAPS,
        cpu: 2,
        task: AtomicU32::new(sched::NONE),
        restarts: AtomicU32::new(0),
        enabled: AtomicBool::new(false),
    },
    Service {
        name: "bureau",
        binary: user::bureau,
        caps: BUREAU_CAPS,
        cpu: 3,
        task: AtomicU32::new(sched::NONE),
        restarts: AtomicU32::new(0),
        enabled: AtomicBool::new(false),
    },
    Service {
        name: "fterminal",
        binary: user::fterminal,
        caps: FTERMINAL_CAPS,
        cpu: 1,
        task: AtomicU32::new(sched::NONE),
        restarts: AtomicU32::new(0),
        enabled: AtomicBool::new(false),
    },
    Service {
        name: "moniteur",
        binary: user::moniteur,
        caps: MONITEUR_CAPS,
        cpu: 2,
        task: AtomicU32::new(sched::NONE),
        restarts: AtomicU32::new(0),
        enabled: AtomicBool::new(false),
    },
    Service {
        name: "navigateur",
        binary: user::navigateur,
        caps: NAVIGATEUR_CAPS,
        cpu: 2,
        task: AtomicU32::new(sched::NONE),
        restarts: AtomicU32::new(0),
        enabled: AtomicBool::new(false),
    },
    Service {
        name: "ssh",
        binary: user::ssh,
        caps: SSH_CAPS,
        cpu: 1,
        task: AtomicU32::new(sched::NONE),
        restarts: AtomicU32::new(0),
        enabled: AtomicBool::new(false),
    },
    Service {
        name: "moteur-js",
        binary: user::moteur_js,
        caps: MOTEUR_JS_CAPS,
        cpu: 2,
        task: AtomicU32::new(sched::NONE),
        restarts: AtomicU32::new(0),
        enabled: AtomicBool::new(false),
    },
    Service {
        name: "notes",
        binary: user::notes,
        caps: NOTES_CAPS,
        cpu: 1,
        task: AtomicU32::new(sched::NONE),
        restarts: AtomicU32::new(0),
        enabled: AtomicBool::new(false),
    },
    Service {
        name: "calculatrice",
        binary: user::calculatrice,
        caps: CALC_CAPS,
        cpu: 1,
        task: AtomicU32::new(sched::NONE),
        restarts: AtomicU32::new(0),
        enabled: AtomicBool::new(false),
    },
];

const MAX_RESTARTS: u32 = 20;

fn launch(s: &Service) {
    match user::spawn_elf(s.name, (s.binary)(), s.caps, s.cpu) {
        Ok(id) => s.task.store(id as u32, Ordering::Release),
        Err(e) => kprintln!("[services] « {} » : lancement impossible ({})", s.name, e),
    }
}

/// Tâche noyau du gestionnaire.
extern "C" fn manager(_: u64) -> ! {
    for s in SERVICES.iter().filter(|s| s.enabled.load(Ordering::Relaxed)) {
        launch(s);
    }
    loop {
        for s in &SERVICES {
            let id = s.task.load(Ordering::Acquire);
            if id == sched::NONE || !sched::is_dead(id as usize) {
                continue;
            }
            let code = sched::reap(id as usize);
            s.task.store(sched::NONE, Ordering::Release);
            if code == 0 {
                // Fin normale (fenêtre fermée, « quitter ») : relance immédiate, non comptée.
                launch(s);
                continue;
            }
            let n = s.restarts.fetch_add(1, Ordering::Relaxed) + 1;
            if n > MAX_RESTARTS {
                kprintln!("[services] « {} » terminé (code {}), trop de relances : abandon", s.name, code);
                continue;
            }
            let why = if code == -100 { "tué par le noyau après une faute" } else { "terminé" };
            // Au-delà de 3 relances, on espace : 1 s, 2 s, … (max 10 s).
            let delay = if n > 3 { (n as u64 - 3).min(10) * 1000 } else { 0 };
            kprintln!("[services] « {} » {} (code {}) → relance n°{} dans {} ms", s.name, why, code, n, delay);
            if delay > 0 {
                sched::sleep_ms(delay);
            }
            launch(s);
        }
        sched::sleep_ms(100);
    }
}

pub fn start(cpu: usize, gui: bool) {
    // Mode graphique : le bureau remplace le terminal texte.
    if gui {
        SERVICES[0].enabled.store(false, Ordering::Relaxed);
        // Zones partagées des applications graphiques, créées avant leur lancement.
        if crate::shm::create(0) && crate::shm::create(1) && crate::shm::create(2) && crate::shm::create(ZONE_ECRAN as usize) && crate::shm::create(ZONE_JS as usize) {
            for i in 2..=5 {
                SERVICES[i].enabled.store(true, Ordering::Relaxed);
            }
            if crate::shm::create(ZONE_NOTES as usize) {
                SERVICES[8].enabled.store(true, Ordering::Relaxed);
            }
            if crate::shm::create(ZONE_CALC as usize) {
                SERVICES[9].enabled.store(true, Ordering::Relaxed);
            }
            // Le navigateur peut afficher son accueil même sans réseau.
            if crate::net::is_up() {
                SERVICES[7].enabled.store(true, Ordering::Relaxed);
            }
        } else {
            kprintln!("[services] mémoire insuffisante pour les zones graphiques");
        }
    }
    // Le service distant n'existe que si le réseau marche et qu'une clé est fournie.
    if crate::net::is_up() && crate::net::SECRET.lock().is_some() {
        crate::net::bind(REMOTE_PORT);
        SERVICES[1].enabled.store(true, Ordering::Relaxed);
        crate::tcp::ecouter(SSH_PORT);
        SERVICES[6].enabled.store(true, Ordering::Relaxed);
    }
    sched::spawn("services", manager, 0, cpu);
}

pub fn describe(out: &mut Buf) {
    let _ = writeln!(out, "Services (gestionnaire : relance automatique) :");
    for s in SERVICES.iter().filter(|s| s.enabled.load(Ordering::Relaxed)) {
        let id = s.task.load(Ordering::Relaxed);
        let _ = writeln!(
            out,
            "  {:<10} tâche n°{:<3} relances : {:<3} poignées : {}",
            s.name,
            if id == sched::NONE { -1 } else { id as i64 },
            s.restarts.load(Ordering::Relaxed),
            s.caps.len()
        );
        for (h, c) in s.caps.iter().enumerate() {
            let _ = writeln!(out, "      poignée {} : {}", h, c.obj.nom());
        }
    }
}
