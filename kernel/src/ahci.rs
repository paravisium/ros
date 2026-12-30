//! Pilote AHCI (disques SATA).
//!
//! Sur la machine de développement, le disque porte Debian. Les écritures
//! (WRITE DMA EXT 0x35) ne sont acceptées QUE dans les fenêtres déclarées au
//! démarrage (paramètre pfs=, fichier verrouillé préparé sous Debian). Toute
//! autre écriture est refusée par le pilote lui-même.

use crate::{cpu, kprintln, paging, pci, pmm};
use core::ptr::{read_volatile, write_volatile};

// Registres de l'HBA
const CAP: usize = 0x00;
const GHC: usize = 0x04;
const PI: usize = 0x0C;
const VS: usize = 0x10;
const CAP2: usize = 0x24;
const BOHC: usize = 0x28;
// Registres d'un port (base 0x100 + 0x80 × n)
const P_CLB: usize = 0x00;
const P_CLBU: usize = 0x04;
const P_FB: usize = 0x08;
const P_FBU: usize = 0x0C;
const P_IS: usize = 0x10;
const P_IE: usize = 0x14;
const P_CMD: usize = 0x18;
const P_TFD: usize = 0x20;
const P_SIG: usize = 0x24;
const P_SSTS: usize = 0x28;
const P_SERR: usize = 0x30;
const P_CI: usize = 0x38;

const CMD_ST: u32 = 1 << 0;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;

const ATA_IDENTIFY: u8 = 0xEC;
const ATA_READ_DMA_EXT: u8 = 0x25;
const ATA_WRITE_DMA_EXT: u8 = 0x35;
const ATA_FLUSH_CACHE_EXT: u8 = 0xEA;
const SIG_ATA: u32 = 0x0000_0101;

pub const SECTOR: u64 = 512;
/// Taille max d'un transfert : une entrée PRDT couvre au plus 4 Mio.
pub const MAX_SECTORS: u64 = 8192;

/// Fenêtres où l'écriture est autorisée : (premier secteur, nombre de secteurs).
pub static WRITE_WINDOWS: crate::sync::SpinLock<([(u64, u64); 16], usize)> =
    crate::sync::SpinLock::new(([(0, 0); 16], 0));

/// Disque initialisé, partagé après la phase 4.
pub static DISK: crate::sync::SpinLock<Option<Disk>> = crate::sync::SpinLock::new(None);

pub struct Disk {
    port: *mut u8,
    cmd_list: u64,  // phys : liste de commandes (1 Kio) + FIS reçus (256 o)
    cmd_table: u64, // phys : table de commande (FIS + PRDT)
    pub sectors: u64,
    pub model: [u8; 40],
}

fn r32(base: *mut u8, off: usize) -> u32 {
    unsafe { read_volatile(base.add(off) as *const u32) }
}
fn w32(base: *mut u8, off: usize, v: u32) {
    unsafe { write_volatile(base.add(off) as *mut u32, v) }
}
fn wait(max_us: u64, mut cond: impl FnMut() -> bool) -> bool {
    let t = cpu::now_us();
    while !cond() {
        if cpu::now_us() - t > max_us {
            return false;
        }
    }
    true
}

unsafe impl Send for Disk {}

impl Disk {
    pub fn model(&self) -> &str {
        core::str::from_utf8(&self.model).unwrap_or("?").trim()
    }

    /// Lit `count` secteurs à partir de `lba` dans la mémoire physique `buf`
    /// (contiguë). Aucune écriture n'est possible avec ce pilote.
    pub fn read(&mut self, lba: u64, count: u64, buf: u64) -> Result<(), &'static str> {
        if count == 0 || count > MAX_SECTORS || lba + count > self.sectors {
            return Err("lecture hors limites");
        }
        self.issue(ATA_READ_DMA_EXT, lba, count as u16, buf, count * SECTOR, false)
    }

    /// Écrit `count` secteurs, seulement si [lba, lba+count) tient entièrement
    /// dans une fenêtre autorisée.
    pub fn write(&mut self, lba: u64, count: u64, buf: u64) -> Result<(), &'static str> {
        if count == 0 || count > MAX_SECTORS {
            return Err("écriture hors limites");
        }
        let (w, n) = *WRITE_WINDOWS.lock();
        if !w[..n].iter().any(|&(s, c)| lba >= s && lba + count <= s + c) {
            return Err("écriture refusée : hors de la fenêtre autorisée");
        }
        self.issue(ATA_WRITE_DMA_EXT, lba, count as u16, buf, count * SECTOR, true)
    }

    /// Vide le cache d'écriture du disque (données réellement sur le support).
    pub fn flush(&mut self) -> Result<(), &'static str> {
        self.issue(ATA_FLUSH_CACHE_EXT, 0, 0, 0, 0, false)
    }

    fn issue(&mut self, cmd: u8, lba: u64, count: u16, buf: u64, bytes: u64, write: bool) -> Result<(), &'static str> {
        let p = self.port;
        if !wait(1_000_000, || r32(p, P_TFD) & 0x88 == 0) {
            return Err("disque occupé (BSY/DRQ)");
        }
        // En-tête de commande 0 : FIS de 5 mots, lecture (W=0), 1 entrée PRDT.
        let hdr = pmm::phys_to_virt(self.cmd_list) as *mut u32;
        let tbl = pmm::phys_to_virt(self.cmd_table);
        unsafe {
            let prdtl = if bytes > 0 { 1 << 16 } else { 0 };
            write_volatile(hdr, 5 | if write { 1 << 6 } else { 0 } | prdtl);
            write_volatile(hdr.add(1), 0);
            write_volatile(hdr.add(2), self.cmd_table as u32);
            write_volatile(hdr.add(3), (self.cmd_table >> 32) as u32);
            core::ptr::write_bytes(tbl, 0, 0x80 + 16);
            // FIS « registre hôte → périphérique »
            let f = tbl;
            *f = 0x27;
            *f.add(1) = 0x80; // C : commande
            *f.add(2) = cmd;
            *f.add(4) = lba as u8;
            *f.add(5) = (lba >> 8) as u8;
            *f.add(6) = (lba >> 16) as u8;
            *f.add(7) = 1 << 6; // mode LBA
            *f.add(8) = (lba >> 24) as u8;
            *f.add(9) = (lba >> 32) as u8;
            *f.add(10) = (lba >> 40) as u8;
            *f.add(12) = count as u8;
            *f.add(13) = (count >> 8) as u8;
            // PRDT
            let prd = tbl.add(0x80) as *mut u32;
            write_volatile(prd, buf as u32);
            write_volatile(prd.add(1), (buf >> 32) as u32);
            write_volatile(prd.add(3), (bytes - 1) as u32);
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        w32(p, P_IS, u32::MAX);
        w32(p, P_CI, 1);
        let ok = wait(5_000_000, || r32(p, P_CI) & 1 == 0 || r32(p, P_IS) & (1 << 30) != 0);
        if r32(p, P_IS) & (1 << 30) != 0 || r32(p, P_TFD) & 1 != 0 {
            return Err("erreur signalée par le disque");
        }
        if !ok {
            return Err("délai dépassé");
        }
        Ok(())
    }
}

/// Initialise le premier disque SATA trouvé.
pub fn init() -> Option<Disk> {
    let (found, n) = pci::find_class::<2>(0x01, 0x06);
    if n == 0 {
        kprintln!("disque       : aucun contrôleur AHCI");
        return None;
    }
    let a = found[0];
    a.enable();
    let Some(abar_phys) = a.mem_bar(5) else {
        kprintln!("disque       : BAR5 AHCI absente");
        return None;
    };
    let hba = paging::map_mmio(abar_phys, 0x1100);
    let (vd, dv) = a.vendor_device();

    // Reprise de contrôle au firmware (BIOS/OS handoff) si nécessaire.
    if r32(hba, CAP2) & 1 != 0 {
        w32(hba, BOHC, r32(hba, BOHC) | 2);
        wait(1_000_000, || r32(hba, BOHC) & 1 == 0);
    }
    w32(hba, GHC, r32(hba, GHC) | (1 << 31)); // mode AHCI
    let cap = r32(hba, CAP);
    let pi = r32(hba, PI);
    let vs = r32(hba, VS);
    kprintln!(
        "AHCI         : {:04x}:{:04x} v{}.{}, {} ports implémentés, NCQ {}",
        vd,
        dv,
        vs >> 16,
        (vs >> 8) & 0xFF,
        pi.count_ones(),
        if cap & (1 << 30) != 0 { "oui" } else { "non" }
    );

    for i in 0..32 {
        if pi & (1 << i) == 0 {
            continue;
        }
        let port = unsafe { hba.add(0x100 + 0x80 * i) };
        let ssts = r32(port, P_SSTS);
        if ssts & 0xF != 3 || (ssts >> 8) & 0xF != 1 || r32(port, P_SIG) != SIG_ATA {
            continue; // pas de disque ATA présent et actif
        }
        // Arrêt du port avant de lui donner nos structures.
        w32(port, P_CMD, r32(port, P_CMD) & !CMD_ST);
        wait(500_000, || r32(port, P_CMD) & CMD_CR == 0);
        w32(port, P_CMD, r32(port, P_CMD) & !CMD_FRE);
        wait(500_000, || r32(port, P_CMD) & CMD_FR == 0);

        let cmd_list = pmm::alloc_zeroed()?;
        let cmd_table = pmm::alloc_zeroed()?;
        let fis = cmd_list + 1024;
        w32(port, P_CLB, cmd_list as u32);
        w32(port, P_CLBU, (cmd_list >> 32) as u32);
        w32(port, P_FB, fis as u32);
        w32(port, P_FBU, (fis >> 32) as u32);
        w32(port, P_SERR, u32::MAX);
        w32(port, P_IS, u32::MAX);
        w32(port, P_IE, 0); // scrutation
        w32(port, P_CMD, r32(port, P_CMD) | CMD_FRE);
        w32(port, P_CMD, r32(port, P_CMD) | CMD_ST);

        let mut d = Disk { port, cmd_list, cmd_table, sectors: 0, model: [b' '; 40] };
        let idb = pmm::alloc_zeroed()?;
        if let Err(e) = d.issue(ATA_IDENTIFY, 0, 0, idb, 512, false) {
            kprintln!("disque       : port {} IDENTIFY : {}", i, e);
            continue;
        }
        let id = unsafe { core::slice::from_raw_parts(pmm::phys_to_virt(idb) as *const u16, 256) };
        for (k, w) in id[27..47].iter().enumerate() {
            d.model[2 * k] = (w >> 8) as u8; // chaîne ATA : octets inversés par mot
            d.model[2 * k + 1] = *w as u8;
        }
        d.sectors = id[100] as u64 | (id[101] as u64) << 16 | (id[102] as u64) << 32 | (id[103] as u64) << 48;
        if d.sectors == 0 {
            d.sectors = id[60] as u64 | (id[61] as u64) << 16;
        }
        pmm::free(idb);
        kprintln!(
            "disque       : port {} « {} », {} secteurs ({} Gio)",
            i,
            d.model(),
            d.sectors,
            d.sectors * SECTOR >> 30
        );
        return Some(d);
    }
    kprintln!("disque       : aucun disque SATA actif");
    None
}

/// Affiche la table de partitions GPT.
pub fn show_gpt(d: &mut Disk) {
    let buf = pmm::alloc_zeroed().expect("mémoire");
    let v = pmm::phys_to_virt(buf);
    if d.read(1, 1, buf).is_err() || unsafe { core::slice::from_raw_parts(v, 8) } != b"EFI PART" {
        kprintln!("GPT          : absente");
        pmm::free(buf);
        return;
    }
    let rd64 = |o: usize| unsafe { (v.add(o) as *const u64).read_unaligned() };
    let rd32 = |o: usize| unsafe { (v.add(o) as *const u32).read_unaligned() };
    let (lba, count, size) = (rd64(72), rd32(80).min(128) as usize, rd32(84) as usize);
    kprintln!("GPT          : {} entrées de {} octets", count, size);
    let per_sector = (SECTOR as usize) / size.max(1);
    for s in 0..count.div_ceil(per_sector.max(1)) {
        if d.read(lba + s as u64, 1, buf).is_err() {
            break;
        }
        for k in 0..per_sector {
            let e = unsafe { v.add(k * size) };
            let first = unsafe { (e.add(32) as *const u64).read_unaligned() };
            let last = unsafe { (e.add(40) as *const u64).read_unaligned() };
            if first == 0 {
                continue;
            }
            let mut name = [0u8; 36];
            let mut n = 0;
            for c in 0..36 {
                let ch = unsafe { (e.add(56 + 2 * c) as *const u16).read_unaligned() };
                if ch == 0 {
                    break;
                }
                name[n] = if ch < 128 { ch as u8 } else { b'?' };
                n += 1;
            }
            kprintln!(
                "  partition  : LBA {:>9} - {:>9} ({:>6} Mio) « {} »",
                first,
                last,
                (last - first + 1) * SECTOR >> 20,
                core::str::from_utf8(&name[..n]).unwrap_or("?")
            );
        }
    }
    pmm::free(buf);
}

/// Mesures : débit séquentiel (blocs de 4 Mio) et latence de lecture 4 Kio aléatoire.
pub fn bench(d: &mut Disk) {
    let pages = MAX_SECTORS * SECTOR / pmm::PAGE;
    let Some(buf) = pmm::alloc_contig(pages) else { return };
    let start_lba = 2048;
    let chunk = MAX_SECTORS * SECTOR;
    let total: u64 = (256u64 << 20).min((d.sectors.saturating_sub(start_lba) * SECTOR) / chunk * chunk);
    if total == 0 {
        return;
    }
    let t = cpu::now_us();
    let mut lba = start_lba;
    while (lba - start_lba) * SECTOR < total {
        if let Err(e) = d.read(lba, MAX_SECTORS, buf) {
            kprintln!("débit disque : erreur {}", e);
            return;
        }
        lba += MAX_SECTORS;
    }
    let us = (cpu::now_us() - t).max(1);
    kprintln!("débit disque : {} Mio lus en {} ms → {} Mo/s (séquentiel, 4 Mio par commande)", total >> 20, us / 1000, total / us);
    let mbps = total / us;

    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    const N: u64 = 1000;
    let t = cpu::now_us();
    for _ in 0..N {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let lba = (x % (d.sectors - 8)) & !7;
        if d.read(lba, 8, buf).is_err() {
            kprintln!("latence      : erreur de lecture");
            return;
        }
    }
    let lat = (cpu::now_us() - t) / N;
    kprintln!("latence 4K   : {} µs par lecture aléatoire (file d'attente 1)", lat);
    *crate::info::DISK_INFO.lock() = Some((d.model, d.sectors, mbps, lat));
    for i in 0..pages {
        pmm::free(buf + i * pmm::PAGE);
    }
}
