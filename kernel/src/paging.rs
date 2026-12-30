//! Tables de pages du noyau (4 niveaux).
//!
//! On remplace celles de Limine par les nôtres :
//! - HHDM : toute la RAM utile mappée en pages de 2 Mio, lecture/écriture, non exécutable ;
//! - noyau : .text en R+X, .rodata en R, .data/.bss en R+W non exécutable (W^X) ;
//! - toutes les entrées noyau sont « globales » (pas de vidage TLB au changement de CR3).

use crate::{arch, cpu, limine, pmm};
use core::sync::atomic::{AtomicU64, Ordering};

const P: u64 = 1 << 0;
const RW: u64 = 1 << 1;
const US: u64 = 1 << 2;
const PWT: u64 = 1 << 3;
const PCD: u64 = 1 << 4;
const PS: u64 = 1 << 7;
const G: u64 = 1 << 8;
const NX: u64 = 1 << 63;
const ADDR: u64 = 0x000F_FFFF_FFFF_F000;
const MIB2: u64 = 2 << 20;

pub static KERNEL_CR3: AtomicU64 = AtomicU64::new(0);

/// Fenêtre virtuelle des registres de périphériques (MMIO), non cachée.
/// Son entrée PML4 est créée au démarrage, avant tout espace utilisateur, pour
/// être partagée par tous.
const MMIO_BASE: u64 = 0xFFFF_C000_0000_0000;
static MMIO_NEXT: AtomicU64 = AtomicU64::new(MMIO_BASE);

unsafe extern "C" {
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __kernel_end: u8;
}

fn table(phys: u64) -> &'static mut [u64; 512] {
    unsafe { &mut *(pmm::phys_to_virt(phys) as *mut [u64; 512]) }
}

fn next(t: &mut [u64; 512], i: usize) -> &'static mut [u64; 512] {
    next_with(t, i, 0)
}

/// `extra` = US pour les tables intermédiaires d'une zone utilisateur.
fn next_with(t: &mut [u64; 512], i: usize, extra: u64) -> &'static mut [u64; 512] {
    if t[i] & P == 0 {
        let f = pmm::alloc_zeroed().expect("mémoire épuisée (tables de pages)");
        t[i] = f | P | RW | extra;
    }
    assert!(t[i] & PS == 0, "conflit avec une page géante");
    table(t[i] & ADDR)
}

#[inline(always)]
fn idx(v: u64, level: u32) -> usize {
    ((v >> (12 + 9 * level)) & 0x1FF) as usize
}

fn map_4k(pml4: u64, v: u64, p: u64, flags: u64) {
    let l1 = next(next(next(table(pml4), idx(v, 3)), idx(v, 2)), idx(v, 1));
    l1[idx(v, 0)] = p | flags | P;
}

fn map_2m(pml4: u64, v: u64, p: u64, flags: u64) {
    let l2 = next(next(table(pml4), idx(v, 3)), idx(v, 2));
    let e = &mut l2[idx(v, 1)];
    if *e & P == 0 {
        *e = p | flags | P | PS;
    }
}

/// Active les protections matérielles sur le cœur courant (BSP et AP).
pub fn harden_cpu() {
    let f = cpu::protections();
    unsafe {
        arch::wrmsr(arch::msr::EFER, arch::rdmsr(arch::msr::EFER) | (1 << 11)); // NXE
        arch::set_cr0(arch::cr0() | (1 << 16)); // WP : le noyau respecte la lecture seule
        let mut cr4 = arch::cr4() | (1 << 7); // PGE : pages globales
        if f.smep {
            cr4 |= 1 << 20;
        }
        if f.smap {
            cr4 |= 1 << 21;
        }
        if f.umip {
            cr4 |= 1 << 11;
        }
        // FSGSBASE reste désactivé : sinon l'espace utilisateur pourrait changer
        // la base de GS avec wrgsbase.
        let _ = f.fsgsbase;
        cr4 &= !(1 << 16);
        arch::set_cr4(cr4);
    }
    cpu::enable_fpu();
    // PAT : l'entrée 1 (sélectionnée par PWT seul) devient « write-combining »,
    // pour un affichage rapide. Les entrées utilisées ailleurs (0 = WB, 3 = UC) ne changent pas.
    unsafe {
        let pat = arch::rdmsr(0x277);
        arch::wrmsr(0x277, (pat & !(0xFF << 8)) | (0x01 << 8));
    }
}

/// Construit les tables du noyau et bascule dessus. Renvoie le nombre de pages-tables utilisées.
pub fn init(mm: &limine::MemmapResponse) -> u64 {
    let before = pmm::stats().0;
    let pml4 = pmm::alloc_zeroed().expect("pas de page pour la PML4");
    let off = pmm::hhdm();

    // 1. HHDM : utilisable, ACPI, chargeur (pile + réponses Limine), noyau, framebuffer.
    for e in mm.entries().filter(|e| matches!(e.kind, 0 | 2 | 3 | 5 | 6 | 7)) {
        let start = e.base & !(MIB2 - 1);
        let end = (e.base + e.length).next_multiple_of(MIB2);
        for p in (start..end).step_by(MIB2 as usize) {
            map_2m(pml4, off + p, p, RW | G | NX);
        }
    }

    // 2. Image du noyau, section par section.
    let ea = limine::EXEC_ADDR.response().expect("adresse du noyau inconnue");
    let sym = |s: &u8| s as *const u8 as u64;
    let sections = unsafe {
        [
            (sym(&__text_start), sym(&__text_end), G),
            (sym(&__rodata_start), sym(&__rodata_end), G | NX),
            (sym(&__data_start), sym(&__kernel_end), RW | G | NX),
        ]
    };
    for (s, e, flags) in sections {
        for v in ((s & !(pmm::PAGE - 1))..e.next_multiple_of(pmm::PAGE)).step_by(pmm::PAGE as usize) {
            map_4k(pml4, v, v - ea.virtual_base + ea.physical_base, flags);
        }
    }

    // 3. Table de la fenêtre MMIO (remplie plus tard par map_mmio).
    next(table(pml4), idx(MMIO_BASE, 3));

    harden_cpu();
    unsafe { arch::set_cr3(pml4) };
    KERNEL_CR3.store(pml4, Ordering::Release);
    before - pmm::stats().0
}

// ---- Espaces d'adressage utilisateur ------------------------------------------

/// Nouvel espace d'adressage : moitié basse vide, moitié haute = noyau (partagée).
pub fn new_address_space() -> u64 {
    let pml4 = pmm::alloc_zeroed().expect("mémoire (PML4)");
    let k = table(KERNEL_CR3.load(Ordering::Acquire));
    let n = table(pml4);
    n[256..].copy_from_slice(&k[256..]);
    pml4
}

/// Mappe une page utilisateur (moitié basse uniquement).
pub fn map_user(pml4: u64, v: u64, p: u64, writable: bool, exec: bool) {
    assert!(v < 0x0000_8000_0000_0000, "adresse utilisateur dans la moitié noyau");
    let mut flags = P | US;
    if writable {
        flags |= RW;
    }
    if !exec {
        flags |= NX;
    }
    let l3 = next_with(table(pml4), idx(v, 3), US);
    let l2 = next_with(l3, idx(v, 2), US);
    let l1 = next_with(l2, idx(v, 1), US);
    l1[idx(v, 0)] = p | flags;
}

/// Traduit une adresse utilisateur en adresse physique, si elle est mappée et
/// accessible au ring 3 à tous les niveaux.
pub fn translate_user(pml4: u64, v: u64) -> Option<u64> {
    if v >= 0x0000_8000_0000_0000 {
        return None;
    }
    let mut t = table(pml4);
    for level in (1..=3).rev() {
        let e = t[idx(v, level)];
        if e & (P | US) != (P | US) || e & PS != 0 {
            return None;
        }
        t = table(e & ADDR);
    }
    let e = t[idx(v, 0)];
    if e & (P | US) != (P | US) {
        return None;
    }
    Some((e & ADDR) | (v & 0xFFF))
}

/// Copie depuis la mémoire d'une tâche, en passant par la HHDM après vérification
/// de chaque page : jamais d'accès direct à une adresse fournie par l'utilisateur.
pub fn copy_from_user(pml4: u64, mut v: u64, out: &mut [u8]) -> bool {
    let mut done = 0;
    while done < out.len() {
        let Some(p) = translate_user(pml4, v) else { return false };
        let n = ((pmm::PAGE - (v & 0xFFF)) as usize).min(out.len() - done);
        unsafe { core::ptr::copy_nonoverlapping(pmm::phys_to_virt(p), out[done..].as_mut_ptr(), n) };
        done += n;
        v += n as u64;
    }
    true
}

/// Libère toute la moitié basse d'un espace d'adressage (pages et tables), puis la PML4.
pub fn free_address_space(pml4: u64) {
    let l4 = table(pml4);
    for e4 in l4[..256].iter().filter(|e| **e & P != 0) {
        let l3 = table(e4 & ADDR);
        for e3 in l3.iter().filter(|e| **e & P != 0) {
            let l2 = table(e3 & ADDR);
            for e2 in l2.iter().filter(|e| **e & P != 0) {
                let l1 = table(e2 & ADDR);
                for e1 in l1.iter().filter(|e| **e & P != 0) {
                    pmm::free(e1 & ADDR);
                }
                pmm::free(e2 & ADDR);
            }
            pmm::free(e3 & ADDR);
        }
        pmm::free(e4 & ADDR);
    }
    pmm::free(pml4);
}

/// Mappe des registres de périphérique (non cachés) et renvoie leur adresse virtuelle.
pub fn map_mmio(phys: u64, size: u64) -> *mut u8 {
    let off = phys & 0xFFF;
    let pages = (off + size).div_ceil(pmm::PAGE);
    let v = MMIO_NEXT.fetch_add(pages * pmm::PAGE, Ordering::Relaxed);
    let pml4 = KERNEL_CR3.load(Ordering::Acquire);
    for i in 0..pages {
        map_4k(pml4, v + i * pmm::PAGE, (phys & !0xFFF) + i * pmm::PAGE, RW | G | NX | PCD | PWT);
    }
    (v + off) as *mut u8
}

/// Traduit une adresse utilisateur accessible en écriture au ring 3.
fn translate_user_w(pml4: u64, v: u64) -> Option<u64> {
    let p = translate_user(pml4, v)?;
    let mut t = table(pml4);
    for level in (1..=3).rev() {
        let e = t[idx(v, level)];
        if e & RW == 0 {
            return None;
        }
        t = table(e & ADDR);
    }
    if t[idx(v, 0)] & RW == 0 { None } else { Some(p) }
}

/// Copie vers la mémoire d'une tâche, page par page, après vérification des droits.
pub fn copy_to_user(pml4: u64, mut v: u64, data: &[u8]) -> bool {
    let mut done = 0;
    while done < data.len() {
        let Some(p) = translate_user_w(pml4, v) else { return false };
        let n = ((pmm::PAGE - (v & 0xFFF)) as usize).min(data.len() - done);
        unsafe { core::ptr::copy_nonoverlapping(data[done..].as_ptr(), pmm::phys_to_virt(p), n) };
        done += n;
        v += n as u64;
    }
    true
}

/// Projette `pages` pages physiques consécutives (registres ou framebuffer) dans un
/// espace utilisateur, en write-combining (PAT entrée 1 : PWT seul).
pub fn map_user_wc(pml4: u64, v: u64, phys: u64, pages: u64) {
    for i in 0..pages {
        let va = v + i * pmm::PAGE;
        assert!(va < 0x0000_8000_0000_0000);
        let l3 = next_with(table(pml4), idx(va, 3), US);
        let l2 = next_with(l3, idx(va, 2), US);
        let l1 = next_with(l2, idx(va, 1), US);
        l1[idx(va, 0)] = (phys + i * pmm::PAGE) | P | RW | US | NX | PWT;
    }
}

/// Retire une projection sans libérer les pages physiques (framebuffer, MMIO).
pub fn unmap_user_no_free(pml4: u64, v: u64, pages: u64) {
    for i in 0..pages {
        let va = v + i * pmm::PAGE;
        let mut t = table(pml4);
        let mut ok = true;
        for level in (1..=3).rev() {
            let e = t[idx(va, level)];
            if e & P == 0 {
                ok = false;
                break;
            }
            t = table(e & ADDR);
        }
        if ok {
            t[idx(va, 0)] = 0;
        }
    }
}
