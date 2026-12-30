//! Protocole de fenêtre entre une application et le bureau.
//!
//! Chaque application graphique possède une zone de mémoire partagée avec le
//! bureau (poignée « mémoire partagée ») :
//!   - page 0 : en-tête (taille, titre, compteur d'images, anneau d'événements) ;
//!   - pages suivantes : les pixels de la fenêtre (0xRRGGBB).
//! L'application dessine puis incrémente `image` ; le bureau recopie. Le bureau
//! dépose les événements (touches, clics) dans l'anneau ; l'application les lit.
//! Aucun appel bloquant entre les deux : une application ne peut pas figer le bureau.

use crate::dessin::Toile;
use crate::{Event, syscall};
use core::sync::atomic::{AtomicU32, Ordering};

pub const MAGIC: u32 = 0x4152_4150; // « PARA »
pub const EVENEMENTS: usize = 128;
pub const MAX_PIXELS: usize = 2048 * 1024; // 8 Mio (plein écran 1920×1080)
pub const EV_CLIC: u32 = 3; // a = boutons, dx/dy = position dans la fenêtre
/// Le bureau demande une nouvelle taille : dx = largeur, dy = hauteur.
pub const EV_TAILLE: u32 = 4;
/// Bouton rouge : l'application doit se terminer (le gestionnaire la relancera).
pub const EV_FERMER: u32 = 5;
/// Molette sous la fenêtre : dy = crans (positif = vers le bas).
pub const EV_MOLETTE: u32 = 6;

#[repr(C)]
pub struct Entete {
    pub magic: AtomicU32,
    pub largeur: AtomicU32,
    pub hauteur: AtomicU32,
    pub image: AtomicU32,
    pub focus: AtomicU32,
    pub ev_tete: AtomicU32,
    pub ev_queue: AtomicU32,
    pub titre_len: AtomicU32,
    pub titre: [u8; 64],
    pub evenements: [Event; EVENEMENTS],
}

pub const SYS_SHM_MAP: u64 = 18;

/// Projette une zone partagée ; renvoie (adresse, taille).
pub fn projeter(cap: u64) -> Option<(*mut u8, usize)> {
    let mut taille = 0u64;
    let r = syscall(SYS_SHM_MAP, cap, &mut taille as *mut u64 as u64, 0, 0);
    if r < 0 { None } else { Some((r as u64 as *mut u8, taille as usize)) }
}

/// Côté application.
pub struct Fenetre {
    pub toile: Toile,
    pub entete: &'static Entete,
    capacite: usize, // pixels disponibles dans la zone
}

impl Fenetre {
    pub fn ouvrir(cap: u64, titre: &str, largeur: u32, hauteur: u32) -> Option<Self> {
        let (base, taille) = projeter(cap)?;
        let px = (largeur * hauteur) as usize;
        if px > MAX_PIXELS || 4096 + px * 4 > taille {
            return None;
        }
        let e = unsafe { &mut *(base as *mut Entete) };
        let n = titre.len().min(64);
        e.titre[..n].copy_from_slice(&titre.as_bytes()[..n]);
        e.titre_len.store(n as u32, Ordering::Relaxed);
        e.largeur.store(largeur, Ordering::Relaxed);
        e.hauteur.store(hauteur, Ordering::Relaxed);
        e.magic.store(MAGIC, Ordering::Release);
        let toile = Toile { px: unsafe { base.add(4096) } as *mut u32, w: largeur as i32, h: hauteur as i32 };
        Some(Self { toile, entete: e, capacite: ((taille - 4096) / 4).min(MAX_PIXELS) })
    }

    /// Prochain événement, s'il y en a.
    pub fn evenement(&self) -> Option<Event> {
        let q = self.entete.ev_queue.load(Ordering::Relaxed);
        let t = self.entete.ev_tete.load(Ordering::Acquire);
        if q == t {
            return None;
        }
        let e = self.entete.evenements[q as usize % EVENEMENTS];
        self.entete.ev_queue.store(q.wrapping_add(1), Ordering::Release);
        Some(e)
    }

    /// Change la taille de la fenêtre (après une demande EV_TAILLE). Le contenu
    /// doit être redessiné ensuite.
    pub fn redimensionner(&mut self, largeur: i32, hauteur: i32) -> bool {
        let (w, h) = (largeur.clamp(200, 1920), hauteur.clamp(120, 1080));
        if (w * h) as usize > self.capacite {
            return false;
        }
        self.toile.w = w;
        self.toile.h = h;
        self.entete.largeur.store(w as u32, Ordering::Relaxed);
        self.entete.hauteur.store(h as u32, Ordering::Relaxed);
        true
    }

    /// Signale au bureau qu'une nouvelle image est prête.
    pub fn presenter(&self) {
        self.entete.image.fetch_add(1, Ordering::Release);
    }

    pub fn a_le_focus(&self) -> bool {
        self.entete.focus.load(Ordering::Relaxed) != 0
    }
}
