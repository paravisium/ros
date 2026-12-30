//! Identification du processeur via CPUID.

use core::arch::x86_64::{__cpuid, __cpuid_count};
use core::sync::atomic::{AtomicU64, Ordering};

/// Fréquence du TSC, fixée au démarrage par `CpuInfo::detect`.
pub static TSC_MHZ: AtomicU64 = AtomicU64::new(0);

/// Temps écoulé depuis la mise sous tension, en microsecondes.
pub fn now_us() -> u64 {
    crate::arch::rdtsc() / TSC_MHZ.load(Ordering::Relaxed).max(1)
}

pub struct CpuInfo {
    brand: [u8; 48],
    pub tsc_mhz: u64,
}

impl CpuInfo {
    pub fn detect() -> Self {
        let max_leaf = __cpuid(0).eax;
        let mut brand = [0u8; 48];
        if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
            for (i, leaf) in (0x8000_0002u32..=0x8000_0004).enumerate() {
                let r = __cpuid(leaf);
                for (j, reg) in [r.eax, r.ebx, r.ecx, r.edx].iter().enumerate() {
                    brand[i * 16 + j * 4..i * 16 + j * 4 + 4].copy_from_slice(&reg.to_le_bytes());
                }
            }
        }
        // Fréquence TSC : CPUID 0x15 (cristal × ratio), sinon 0x16 (fréquence de base).
        let mut tsc_mhz = 0;
        if max_leaf >= 0x15 {
            let r = __cpuid(0x15);
            if r.eax != 0 && r.ecx != 0 {
                tsc_mhz = r.ecx as u64 * r.ebx as u64 / r.eax as u64 / 1_000_000;
            }
        }
        if tsc_mhz == 0 && max_leaf >= 0x16 {
            tsc_mhz = (__cpuid(0x16).eax & 0xFFFF) as u64;
        }
        if tsc_mhz == 0 {
            tsc_mhz = calibrate_tsc_pit();
        }
        TSC_MHZ.store(tsc_mhz, Ordering::Relaxed);
        Self { brand, tsc_mhz }
    }

    /// Nom du processeur seulement (sans étalonnage du TSC).
    pub fn detect_brand() -> Self {
        let mut brand = [0u8; 48];
        for (i, leaf) in (0x8000_0002u32..=0x8000_0004).enumerate() {
            let r = __cpuid(leaf);
            for (j, reg) in [r.eax, r.ebx, r.ecx, r.edx].iter().enumerate() {
                brand[i * 16 + j * 4..i * 16 + j * 4 + 4].copy_from_slice(&reg.to_le_bytes());
            }
        }
        Self { brand, tsc_mhz: TSC_MHZ.load(Ordering::Relaxed) }
    }

    pub fn brand(&self) -> &str {
        let end = self.brand.iter().position(|&b| b == 0).unwrap_or(48);
        core::str::from_utf8(&self.brand[..end]).unwrap_or("?").trim()
    }
}

/// Étalonnage du TSC sur 10 ms avec le canal 2 du PIT 8254 (1,193182 MHz).
/// Utilisé quand CPUID ne donne pas la fréquence (cas de KVM). 0 si échec.
fn calibrate_tsc_pit() -> u64 {
    use crate::arch::{inb, outb, rdtsc};
    const PIT_HZ: u64 = 1_193_182;
    const MS: u64 = 10;
    let count = (PIT_HZ * MS / 1000) as u16;
    unsafe {
        let p61 = inb(0x61);
        outb(0x61, (p61 & !0x02) & !0x01); // haut-parleur coupé, gate bas
        outb(0x43, 0b1011_0000); // canal 2, poids faible/fort, mode 0
        outb(0x42, count as u8);
        outb(0x42, (count >> 8) as u8);
        let v = inb(0x61);
        outb(0x61, v | 0x01); // gate haut : le décompte démarre
        let t0 = rdtsc();
        let mut spins = 0u64;
        while inb(0x61) & 0x20 == 0 {
            spins += 1;
            if spins > 50_000_000 {
                outb(0x61, p61);
                return 0;
            }
        }
        let t1 = rdtsc();
        outb(0x61, p61);
        (t1 - t0) / (MS * 1000)
    }
}

/// Taille de la zone XSAVE (0 si XSAVE indisponible).
pub static XSAVE_SIZE: AtomicU64 = AtomicU64::new(0);
pub static HAS_XSAVEOPT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Active FPU/SSE/AVX pour l'espace utilisateur (le noyau, lui, n'en utilise jamais).
pub fn enable_fpu() {
    let l1 = __cpuid(1);
    if l1.ecx & (1 << 26) == 0 {
        return; // pas de XSAVE
    }
    unsafe {
        // CR4 : OSFXSR | OSXMMEXCPT | OSXSAVE
        crate::arch::set_cr4(crate::arch::cr4() | (1 << 9) | (1 << 10) | (1 << 18));
        // CR0 : MP=1, EM=0, TS=0
        crate::arch::set_cr0((crate::arch::cr0() | (1 << 1)) & !((1 << 2) | (1 << 3)));
        let supported = __cpuid_count(0xD, 0).eax as u64;
        crate::arch::xsetbv0(supported & 0b111); // x87 | SSE | AVX
    }
    XSAVE_SIZE.store(__cpuid_count(0xD, 0).ebx as u64, Ordering::Relaxed);
    HAS_XSAVEOPT.store(__cpuid_count(0xD, 1).eax & 1 != 0, Ordering::Relaxed);
}

pub struct Protections {
    pub smep: bool,
    pub smap: bool,
    pub umip: bool,
    pub fsgsbase: bool,
}

pub fn protections() -> Protections {
    let l7 = __cpuid_count(7, 0);
    Protections {
        smep: l7.ebx & (1 << 7) != 0,
        smap: l7.ebx & (1 << 20) != 0,
        umip: l7.ecx & (1 << 2) != 0,
        fsgsbase: l7.ebx & 1 != 0,
    }
}

/// x2APIC + timer TSC-deadline + RDPID (identification du cœur).
pub fn has_required() -> bool {
    let l1 = __cpuid(1);
    let l7 = __cpuid_count(7, 0);
    l1.ecx & (1 << 21) != 0 && l1.ecx & (1 << 24) != 0 && l7.ecx & (1 << 22) != 0
}

/// Liste des fonctions CPU utiles au noyau : (nom, présent).
pub fn features() -> [(&'static str, bool); 12] {
    let l1 = __cpuid(1);
    let l7 = __cpuid_count(7, 0);
    let ext = __cpuid(0x8000_0007);
    let bit = |r: u32, b: u32| r & (1 << b) != 0;
    [
        ("x2apic", bit(l1.ecx, 21)),
        ("tsc-deadline", bit(l1.ecx, 24)),
        ("tsc-invariant", bit(ext.edx, 8)),
        ("pcid", bit(l1.ecx, 17)),
        ("invpcid", bit(l7.ebx, 10)),
        ("fsgsbase", bit(l7.ebx, 0)),
        ("smep", bit(l7.ebx, 7)),
        ("smap", bit(l7.ebx, 20)),
        ("pku", bit(l7.ecx, 3)),
        ("avx2", bit(l7.ebx, 5)),
        ("xsave", bit(l1.ecx, 26)),
        ("hybride", bit(l7.edx, 15)),
    ]
}
