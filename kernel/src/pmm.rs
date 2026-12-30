//! Allocateur de pages physiques (4 Kio).
//!
//! Deux sources, toutes deux en O(1) :
//! 1. une pile intrusive des pages libérées (le lien est stocké dans la page
//!    elle-même, via la HHDM) ;
//! 2. des régions jamais servies, consommées par incrément (« bump »).
//! Aucun coût d'initialisation proportionnel à la RAM.

use crate::limine::MemmapResponse;
use crate::sync::SpinLock;
use core::sync::atomic::{AtomicU64, Ordering};

pub const PAGE: u64 = 4096;
const MAX_REGIONS: usize = 128;

struct Pmm {
    regions: [(u64, u64); MAX_REGIONS],
    n: usize,
    cur: usize,
    free_list: u64,
    free: u64,
    total: u64,
}

static PMM: SpinLock<Pmm> =
    SpinLock::new(Pmm { regions: [(0, 0); MAX_REGIONS], n: 0, cur: 0, free_list: 0, free: 0, total: 0 });
static HHDM: AtomicU64 = AtomicU64::new(0);

#[inline(always)]
pub fn hhdm() -> u64 {
    HHDM.load(Ordering::Relaxed)
}

#[inline(always)]
pub fn phys_to_virt(p: u64) -> *mut u8 {
    (p + hhdm()) as *mut u8
}

pub fn init(hhdm_offset: u64, mm: &MemmapResponse) {
    HHDM.store(hhdm_offset, Ordering::Relaxed);
    let mut p = PMM.lock();
    for e in mm.entries().filter(|e| e.kind == 0) {
        // On laisse le premier Mio (page 0 = pointeur nul, zones héritées du BIOS).
        let base = e.base.max(0x10_0000).next_multiple_of(PAGE);
        let end = (e.base + e.length) & !(PAGE - 1);
        if end > base && p.n < MAX_REGIONS {
            let n = p.n;
            p.regions[n] = (base, end);
            p.n += 1;
            p.total += (end - base) / PAGE;
        }
    }
    p.free = p.total;
}

pub fn alloc() -> Option<u64> {
    let mut p = PMM.lock();
    if p.free_list != 0 {
        let f = p.free_list;
        p.free_list = unsafe { (phys_to_virt(f) as *const u64).read() };
        p.free -= 1;
        return Some(f);
    }
    while p.cur < p.n {
        let c = p.cur;
        let (b, e) = p.regions[c];
        if b < e {
            p.regions[c].0 = b + PAGE;
            p.free -= 1;
            return Some(b);
        }
        p.cur += 1;
    }
    None
}

/// `n` pages physiquement contiguës (piles noyau). Jamais libérées pour l'instant.
pub fn alloc_contig(n: u64) -> Option<u64> {
    let mut p = PMM.lock();
    for i in p.cur..p.n {
        let (b, e) = p.regions[i];
        if e - b >= n * PAGE {
            p.regions[i].0 = b + n * PAGE;
            p.free -= n;
            return Some(b);
        }
    }
    None
}

pub fn alloc_zeroed() -> Option<u64> {
    let f = alloc()?;
    unsafe { core::ptr::write_bytes(phys_to_virt(f), 0, PAGE as usize) };
    Some(f)
}

pub fn free(f: u64) {
    debug_assert!(f % PAGE == 0 && f != 0);
    let mut p = PMM.lock();
    unsafe { (phys_to_virt(f) as *mut u64).write(p.free_list) };
    p.free_list = f;
    p.free += 1;
}

/// (pages libres, pages totales)
pub fn stats() -> (u64, u64) {
    let p = PMM.lock();
    (p.free, p.total)
}
