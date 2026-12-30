//! Moteur JavaScript de R OS (Boa), dans un programme isolé.
//!
//! Poignée unique : 0 = zone partagée avec le navigateur. Pas de réseau, pas
//! de fichiers, pas d'écran : le navigateur lui confie la page et ses scripts
//! (qu'il a téléchargés), le moteur les exécute sur sa copie du DOM et renvoie
//! le HTML obtenu. Les clics sur les éléments écoutés lui sont transmis.
//!
//! Zone (8 Mio) : en-tête de mots de 32 bits
//!   [0] état : 0 libre, 1 requête du navigateur, 2 réponse prête
//!   [1] genre : 1 page, 2 événement   [2] cible (nœud)   [3] taille requête
//!   [4] taille réponse   [5] largeur   [6] hauteur   [7] drapeaux réponse
//! Requête à +4096, réponse à +4 Mio : enregistrements (octet de type, u32, octets).

#![feature(restricted_std)]
#![no_main]

mod allocateur;
mod natifs;
mod systeme;

#[allow(dead_code)]
#[path = "../../navigateur/src/css.rs"]
mod css;
#[allow(dead_code)]
#[path = "../../navigateur/src/dom.rs"]
mod dom;

extern crate alloc;

use boa_engine::context::time::JsInstant;
use boa_engine::context::Clock;
use boa_engine::{js_string, Context, JsValue, Source};
use std::rc::Rc;

use ros_user as sys;

const ZONE: u64 = 0;
const REQUETE: usize = 4096;
const REPONSE: usize = 4 << 20;
const PILE: usize = 8 << 20;

const PRELUDE: &str = include_str!("prelude.js");

struct Horloge;
impl Clock for Horloge {
    fn now(&self) -> JsInstant {
        // TSC du N95 ≈ 1,7 GHz : précision suffisante pour les minuteurs
        let ms = systeme::tsc() / 1_700_000;
        JsInstant::new(ms / 1000, ((ms % 1000) * 1_000_000) as u32)
    }
    fn system_time_millis(&self) -> i64 {
        sys::syscall(29, 0, 0, 0, 0) * 1000
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    allocateur::initialiser();
    let Some(pile) = sys::mem_alloc(PILE) else { sys::exit(2) };
    let haut = pile as usize + PILE;
    unsafe { core::arch::asm!("mov rsp, {0}", "call {1}", in(reg) haut, sym principal, options(noreturn)) }
}

struct Zone {
    base: *mut u8,
}

impl Zone {
    fn mot(&self, i: usize) -> u32 {
        unsafe { (self.base as *const u32).add(i).read_volatile() }
    }
    fn ecrire_mot(&self, i: usize, v: u32) {
        unsafe { (self.base as *mut u32).add(i).write_volatile(v) }
    }
    fn requete(&self) -> &[u8] {
        let n = (self.mot(3) as usize).min(REPONSE - REQUETE);
        unsafe { core::slice::from_raw_parts(self.base.add(REQUETE), n) }
    }
    fn repondre(&self, parties: &[(u8, &[u8])], drapeaux: u32) {
        let max = (8 << 20) - REPONSE - 16;
        let mut o = 0;
        for (t, d) in parties {
            let n = d.len().min(max.saturating_sub(o + 5));
            unsafe {
                let p = self.base.add(REPONSE + o);
                *p = *t;
                core::ptr::copy_nonoverlapping((n as u32).to_le_bytes().as_ptr(), p.add(1), 4);
                core::ptr::copy_nonoverlapping(d.as_ptr(), p.add(5), n);
            }
            o += 5 + n;
        }
        self.ecrire_mot(4, o as u32);
        self.ecrire_mot(7, drapeaux);
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        self.ecrire_mot(0, 2);
    }
}

/// Enregistrements (type, contenu) d'une requête.
fn enregistrements(mut d: &[u8]) -> Vec<(u8, &[u8])> {
    let mut v = Vec::new();
    while d.len() >= 5 {
        let t = d[0];
        let n = u32::from_le_bytes([d[1], d[2], d[3], d[4]]) as usize;
        let n = n.min(d.len() - 5);
        v.push((t, &d[5..5 + n]));
        d = &d[5 + n..];
    }
    v
}

static mut CONTEXTE: Option<Context> = None;

fn contexte() -> &'static mut Option<Context> {
    unsafe { &mut *core::ptr::addr_of_mut!(CONTEXTE) }
}

fn executer(ctx: &mut Context, code: &str, nom: &str) -> Option<JsValue> {
    match ctx.eval(Source::from_bytes(code)) {
        Ok(v) => {
            let _ = ctx.run_jobs();
            Some(v)
        }
        Err(e) => {
            let msg = e.to_string();
            natifs::journal(&format!("[erreur] {} : {}", nom, msg.chars().take(300).collect::<String>()));
            let _ = ctx.run_jobs();
            None
        }
    }
}

fn charger_page(z: &Zone) {
    let req = z.requete().to_vec();
    let parties = enregistrements(&req);
    let mut url = "";
    let mut html: &[u8] = b"";
    let mut scripts: Vec<(String, &[u8])> = Vec::new();
    let mut nom = String::new();
    for (t, d) in &parties {
        match t {
            b'U' => url = core::str::from_utf8(d).unwrap_or(""),
            b'H' => html = d,
            b'N' => nom = String::from_utf8_lossy(d).into_owned(),
            b'S' => scripts.push((core::mem::take(&mut nom), d)),
            _ => {}
        }
    }
    natifs::nouveau_document(dom::analyser(html));
    *contexte() = None;
    let mut ctx = match Context::builder().clock(Rc::new(Horloge)).build() {
        Ok(c) => c,
        Err(_) => {
            z.repondre(&[(b'L', b"[erreur] contexte JavaScript impossible")], 0);
            return;
        }
    };
    {
        let l = ctx.runtime_limits_mut();
        l.set_loop_iteration_limit(50_000_000);
        l.set_recursion_limit(2000);
    }
    natifs::enregistrer(&mut ctx, url, z.mot(5), z.mot(6));
    executer(&mut ctx, PRELUDE, "prélude");
    for (k, (n, code)) in scripts.iter().enumerate() {
        let code = String::from_utf8_lossy(code);
        let nom = if n.is_empty() { format!("script {}", k + 1) } else { n.clone() };
        executer(&mut ctx, &code, &nom);
    }
    executer(&mut ctx, "__ros_fin_chargement()", "chargement");
    *contexte() = Some(ctx);
    repondre_document(z, 0);
}

fn evenement(z: &Zone) {
    let cible = z.mot(2);
    let Some(ctx) = contexte().as_mut() else {
        z.repondre(&[], 0);
        return;
    };
    let r = executer(ctx, &format!("__ros_evenement('click', {})", cible), "événement");
    let empeche = r.map(|v| v.to_boolean()).unwrap_or(false);
    executer(ctx, "__ros_minuteurs(400)", "minuteurs");
    repondre_document(z, empeche as u32);
}

fn repondre_document(z: &Zone, drapeaux: u32) {
    if let Some(ctx) = contexte().as_mut() {
        executer(ctx, "__ros_marquer()", "marquage");
        let _ = js_string!("");
    }
    let html = natifs::serialiser_document();
    let log = natifs::vider_journal();
    z.repondre(&[(b'H', html.as_bytes()), (b'L', log.as_bytes())], drapeaux);
}

extern "C" fn principal() -> ! {
    let Some((base, _)) = ros_user::fenetre::projeter(ZONE) else { sys::exit(1) };
    let z = Zone { base };
    loop {
        if z.mot(0) == 1 {
            core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
            match z.mot(1) {
                1 => charger_page(&z),
                2 => evenement(&z),
                _ => z.repondre(&[], 0),
            }
        }
        sys::sleep_ms(4);
    }
}
