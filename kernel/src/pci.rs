//! Bus PCI : accès à l'espace de configuration par les ports 0xCF8/0xCFC.

use crate::arch::{inl, outl};

#[derive(Clone, Copy, Debug)]
pub struct Addr {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
}

impl Addr {
    fn cfg(&self, off: u8) -> u32 {
        0x8000_0000 | (self.bus as u32) << 16 | (self.dev as u32) << 11 | (self.func as u32) << 8 | (off as u32 & 0xFC)
    }
    pub fn read32(&self, off: u8) -> u32 {
        unsafe {
            outl(0xCF8, self.cfg(off));
            inl(0xCFC)
        }
    }
    pub fn write32(&self, off: u8, v: u32) {
        unsafe {
            outl(0xCF8, self.cfg(off));
            outl(0xCFC, v);
        }
    }
    pub fn vendor_device(&self) -> (u16, u16) {
        let v = self.read32(0);
        (v as u16, (v >> 16) as u16)
    }
    /// Active le décodage E/S + mémoire et le bus mastering (DMA) ; coupe INTx.
    pub fn enable(&self) {
        let cmd = self.read32(0x04) & 0xFFFF;
        self.write32(0x04, cmd | 0x1 | 0x2 | 0x4 | (1 << 10));
    }
    /// Position d'une capacité PCI (liste chaînée à partir de 0x34).
    pub fn capacite(&self, id: u8) -> Option<u8> {
        if (self.read32(0x04) >> 16) & 0x10 == 0 {
            return None;
        }
        let mut p = (self.read32(0x34) & 0xFC) as u8;
        for _ in 0..48 {
            if p == 0 {
                return None;
            }
            let v = self.read32(p);
            if v as u8 == id {
                return Some(p);
            }
            p = ((v >> 8) & 0xFC) as u8;
        }
        None
    }

    /// Désactive la mise en veille du lien PCIe (ASPM L0s/L1) et CLKREQ.
    pub fn desactiver_aspm(&self) -> bool {
        let Some(c) = self.capacite(0x10) else { return false };
        let off = c + 0x10; // Link Control (16 bits bas)
        let v = self.read32(off);
        self.write32(off, v & !0x0103);
        true
    }

    /// Base d'E/S d'une BAR de type port (bit 0 = 1), sinon None.
    pub fn io_bar(&self, n: u8) -> Option<u16> {
        let b = self.read32(0x10 + 4 * n);
        if b & 1 == 1 { Some((b & 0xFFFC) as u16) } else { None }
    }
}

impl Addr {
    /// Adresse physique d'une BAR mémoire (32 ou 64 bits).
    pub fn mem_bar(&self, n: u8) -> Option<u64> {
        let lo = self.read32(0x10 + 4 * n);
        if lo & 1 != 0 {
            return None;
        }
        let mut a = (lo & !0xF) as u64;
        if (lo >> 1) & 3 == 2 {
            a |= (self.read32(0x14 + 4 * n) as u64) << 32;
        }
        if a == 0 { None } else { Some(a) }
    }
}

/// Parcourt tous les périphériques PCI.
pub fn for_each(mut f: impl FnMut(Addr)) {
    for bus in 0..=255u8 {
        for dev in 0..32u8 {
            for func in 0..8u8 {
                let a = Addr { bus, dev, func };
                if a.vendor_device().0 == 0xFFFF {
                    if func == 0 {
                        break;
                    }
                    continue;
                }
                f(a);
                if func == 0 && (a.read32(0x0C) >> 16) & 0x80 == 0 {
                    break;
                }
            }
        }
    }
}

/// Cherche jusqu'à N périphériques d'une classe/sous-classe donnée.
pub fn find_class<const N: usize>(class: u8, subclass: u8) -> ([Addr; N], usize) {
    let mut out = [Addr { bus: 0, dev: 0, func: 0 }; N];
    let mut n = 0;
    for_each(|a| {
        let c = a.read32(0x08);
        if (c >> 24) as u8 == class && (c >> 16) as u8 == subclass && n < N {
            out[n] = a;
            n += 1;
        }
    });
    (out, n)
}

/// Cherche jusqu'à N périphériques (fournisseur, modèle) sur tous les bus.
pub fn find<const N: usize>(vendor: u16, device: u16) -> ([Addr; N], usize) {
    let mut out = [Addr { bus: 0, dev: 0, func: 0 }; N];
    let mut n = 0;
    for bus in 0..=255u8 {
        for dev in 0..32u8 {
            for func in 0..8u8 {
                let a = Addr { bus, dev, func };
                let (v, d) = a.vendor_device();
                if v == 0xFFFF {
                    if func == 0 {
                        break; // pas de périphérique à cet emplacement
                    }
                    continue;
                }
                if v == vendor && d == device && n < N {
                    out[n] = a;
                    n += 1;
                }
                // Fonction 0 non multifonction : inutile de tester 1..7.
                if func == 0 && (a.read32(0x0C) >> 16) & 0x80 == 0 {
                    break;
                }
            }
        }
    }
    (out, n)
}
