//! Zones de mémoire partagée attribuées par capacité.
//!
//! Créées au démarrage par le gestionnaire de services (une par application
//! graphique), elles sont projetées à une adresse fixe dans chaque programme qui
//! en détient la poignée. Leurs pages appartiennent au noyau : elles ne sont
//! jamais libérées avec l'espace d'adressage d'un programme.

use crate::sync::SpinLock;
use crate::{paging, pmm};

pub const MAX_ZONES: usize = 8;
/// Pages par zone : 4 Kio d'en-tête + jusqu'à ~4 Mio de pixels.
pub const ZONE_PAGES: u64 = 2049; // 4 Kio d'en-tête + 8 Mio de pixels (plein écran)
/// Adresse de projection : BASE + id × PAS.
pub const BASE: u64 = 0x0000_3000_0000_0000;
pub const STEP: u64 = 0x0000_0001_0000_0000;

struct Zone {
    /// Page physique contenant la liste des pages de la zone (u64 chacune).
    list: [u64; 5],
    pages: u64,
}

static ZONES: SpinLock<[Option<Zone>; MAX_ZONES]> = SpinLock::new([const { None }; MAX_ZONES]);

fn page_of(z: &Zone, i: u64) -> u64 {
    let (l, k) = ((i / 512) as usize, (i % 512) as usize);
    unsafe { (pmm::phys_to_virt(z.list[l]) as *const u64).add(k).read() }
}

/// Crée la zone `id` (pages mises à zéro).
pub fn create(id: usize) -> bool {
    let mut zs = ZONES.lock();
    if id >= MAX_ZONES || zs[id].is_some() {
        return false;
    }
    let mut z = Zone { list: [0; 5], pages: ZONE_PAGES };
    for l in z.list.iter_mut() {
        let Some(p) = pmm::alloc_zeroed() else { return false };
        *l = p;
    }
    for i in 0..ZONE_PAGES {
        let Some(p) = pmm::alloc_zeroed() else { return false };
        let (l, k) = ((i / 512) as usize, (i % 512) as usize);
        unsafe { (pmm::phys_to_virt(z.list[l]) as *mut u64).add(k).write(p) };
    }
    zs[id] = Some(z);
    true
}

/// Projette la zone dans l'espace `pml4` ; renvoie (adresse, taille en octets).
pub fn map(id: usize, pml4: u64, writable: bool) -> Option<(u64, u64)> {
    let zs = ZONES.lock();
    let z = zs.get(id)?.as_ref()?;
    let base = BASE + id as u64 * STEP;
    for i in 0..z.pages {
        paging::map_user(pml4, base + i * pmm::PAGE, page_of(z, i), writable, false);
    }
    Some((base, z.pages * pmm::PAGE))
}

/// Retire la zone d'un espace d'adressage sans libérer ses pages.
pub fn unmap(id: usize, pml4: u64) {
    let zs = ZONES.lock();
    if let Some(Some(z)) = zs.get(id) {
        paging::unmap_user_no_free(pml4, BASE + id as u64 * STEP, z.pages);
    }
}
