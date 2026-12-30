//! Pilote Realtek RTL8168/8111 (Ethernet gigabit), par ports d'E/S, en scrutation.
//!
//! Anneaux de descripteurs de 16 octets : opts1 (OWN|EOR|FS|LS|taille), opts2,
//! adresse physique du tampon. OWN = 1 → le descripteur appartient à la carte.

use crate::arch::{inb, inl, inw, outb, outl, outw};
use crate::{cpu, pci, pmm};
use core::sync::atomic::{Ordering, fence};

const MAC0: u16 = 0x00;
const MAR0: u16 = 0x08;
const TX_DESC: u16 = 0x20;
const CHIP_CMD: u16 = 0x37;
const TX_POLL: u16 = 0x38;
const INTR_MASK: u16 = 0x3C;
const INTR_STATUS: u16 = 0x3E;
const TX_CONFIG: u16 = 0x40;
const RX_CONFIG: u16 = 0x44;
const CFG9346: u16 = 0x50;
const PHY_STATUS: u16 = 0x6C;
const RX_MAX_SIZE: u16 = 0xDA;
const OCPDR: u16 = 0xB0; // accès OCP du MAC (puces 8168g et plus récentes)
const MCU: u16 = 0xD3;
const MISC: u16 = 0xF0;
// MCU
const NOW_IS_OOB: u8 = 1 << 7;
const RXTX_EMPTY: u8 = (1 << 5) | (1 << 4);
const LINK_LIST_RDY: u8 = 1 << 1;
// MISC
const RXDV_GATED_EN: u32 = 1 << 19;
// TxConfig
const TXCFG_AUTO_FIFO: u32 = 1 << 7;
const TXCFG_EMPTY: u32 = 1 << 11;
const RX_DESC: u16 = 0xE4;
const MAX_TX_SIZE: u16 = 0xEC;

const OWN: u32 = 1 << 31;
const EOR: u32 = 1 << 30;
const FS: u32 = 1 << 29;
const LS: u32 = 1 << 28;

const RX_N: usize = 256;
const TX_N: usize = 16;
const BUF: usize = 2048;

pub struct Rtl8168 {
    pub pci: pci::Addr,
    io: u16,
    pub mac: [u8; 6],
    rx_ring: u64,
    tx_ring: u64,
    rx_buf: [u64; RX_N],
    tx_buf: [u64; TX_N],
    rx_i: usize,
    tx_i: usize,
    /// Diagnostic : trames reçues / émises par le pilote.
    pub rx_count: u64,
    pub tx_count: u64,
    /// Émissions bloquées (puis relancées) depuis le démarrage.
    pub tx_stalls: u64,
    pub tx_resets: u64,
    pub xid: u32,
}

#[derive(Debug)]
pub struct Link {
    pub up: bool,
    pub mbps: u32,
    pub full_duplex: bool,
}

fn desc(ring: u64, i: usize) -> *mut u32 {
    pmm::phys_to_virt(ring + 16 * i as u64) as *mut u32
}

unsafe fn set_desc(d: *mut u32, opts1: u32, addr: u64) {
    unsafe {
        d.add(1).write_volatile(0);
        d.add(2).write_volatile(addr as u32);
        d.add(3).write_volatile((addr >> 32) as u32);
        fence(Ordering::SeqCst);
        d.write_volatile(opts1);
    }
}

/// Attend qu'une condition devienne vraie (délai max en µs). Renvoie false si expiré.
fn wait(max_us: u64, mut cond: impl FnMut() -> bool) -> bool {
    let t = cpu::now_us();
    while !cond() {
        if cpu::now_us() - t > max_us {
            return false;
        }
    }
    true
}

fn mac_ocp_read(io: u16, reg: u32) -> u32 {
    unsafe {
        outl(io + OCPDR, reg << 15);
        inl(io + OCPDR) & 0xFFFF
    }
}

fn mac_ocp_write(io: u16, reg: u32, data: u32) {
    unsafe { outl(io + OCPDR, (1 << 31) | (reg << 15) | (data & 0xFFFF)) }
}

/// Séquence de reprise en main des puces 8168g/h (repris du pilote Linux r8169,
/// `rtl_hw_init_8168g`) : sortie du mode géré par le firmware (OOB), porte de
/// réception ouverte. Après un arrêt de Linux, la réception reste sinon bloquée.
fn hw_init_8168g(io: u16) {
    unsafe {
        outl(io + MISC, inl(io + MISC) | RXDV_GATED_EN);
        wait(50_000, || inl(io + TX_CONFIG) & TXCFG_EMPTY != 0);
        wait(50_000, || inb(io + MCU) & RXTX_EMPTY == RXTX_EMPTY);
        outb(io + CHIP_CMD, inb(io + CHIP_CMD) & !0x0C);
        let t = cpu::now_us();
        while cpu::now_us() - t < 1000 {}
        outb(io + MCU, inb(io + MCU) & !NOW_IS_OOB);
        let v = mac_ocp_read(io, 0xE8DE);
        mac_ocp_write(io, 0xE8DE, v & !(1 << 14));
        wait(100_000, || inb(io + MCU) & LINK_LIST_RDY != 0);
        let v = mac_ocp_read(io, 0xE8DE);
        mac_ocp_write(io, 0xE8DE, v | (1 << 15));
        wait(100_000, || inb(io + MCU) & LINK_LIST_RDY != 0);
    }
}

impl Rtl8168 {
    pub fn init(addr: pci::Addr) -> Result<Self, &'static str> {
        addr.enable();
        // Pas de mise en veille du lien PCIe : sur les RTL8111H, la carte ne s'en
        // réveille pas toujours (Linux la désactive aussi pour cette famille).
        addr.desactiver_aspm();
        let io = addr.io_bar(0).ok_or("BAR0 n'est pas un port d'E/S")?;
        // Identifiant de la puce (bits 20-30 de TxConfig, cf. r8169 « XID »).
        let xid = unsafe { inl(io + TX_CONFIG) } >> 20 & 0x7CF;
        // Famille 8168g et plus récente (8168h = 0x541) : reprise en main OOB.
        if xid >= 0x4C0 {
            hw_init_8168g(io);
        }

        unsafe {
            outb(io + CHIP_CMD, 0x10); // reset logiciel
            let t = cpu::now_us();
            while inb(io + CHIP_CMD) & 0x10 != 0 {
                if cpu::now_us() - t > 100_000 {
                    return Err("reset de la carte expiré");
                }
            }
        }
        let mut mac = [0u8; 6];
        for (i, m) in mac.iter_mut().enumerate() {
            *m = unsafe { inb(io + MAC0 + i as u16) };
        }

        let rx_ring = pmm::alloc_zeroed().ok_or("mémoire")?;
        let tx_ring = pmm::alloc_zeroed().ok_or("mémoire")?;
        let mut rx_buf = [0u64; RX_N];
        let mut tx_buf = [0u64; TX_N];
        for pair in rx_buf.chunks_mut(2).chain(tx_buf.chunks_mut(2)) {
            let page = pmm::alloc_zeroed().ok_or("mémoire")?;
            pair[0] = page;
            pair[1] = page + BUF as u64;
        }
        for (i, &b) in rx_buf.iter().enumerate() {
            let eor = if i == RX_N - 1 { EOR } else { 0 };
            unsafe { set_desc(desc(rx_ring, i), OWN | eor | BUF as u32, b) };
        }
        unsafe {
            let d = desc(tx_ring, TX_N - 1);
            d.write_volatile(EOR);
        }

        unsafe {
            outb(io + CFG9346, 0xC0); // déverrouille les registres de configuration
            outb(io + 0x53, inb(io + 0x53) & !0x80); // Config2 : CLKREQ coupé
            outb(io + 0x56, inb(io + 0x56) & !0x01); // Config5 : ASPM coupé
            outw(io + RX_MAX_SIZE, BUF as u16);
            outb(io + MAX_TX_SIZE, 0x3B);
            outl(io + TX_DESC, tx_ring as u32);
            outl(io + TX_DESC + 4, (tx_ring >> 32) as u32);
            outl(io + RX_DESC, rx_ring as u32);
            outl(io + RX_DESC + 4, (rx_ring >> 32) as u32);
            outb(io + CFG9346, 0x00);
            outl(io + MISC, inl(io + MISC) & !RXDV_GATED_EN); // ouvre la réception
            outb(io + CHIP_CMD, 0x0C); // RE | TE
            // IFG standard, rafales DMA illimitées, FIFO automatique (8168e et plus).
            outl(io + TX_CONFIG, 0x0300_0700 | TXCFG_AUTO_FIFO);
            // Comme r8169 : RX128_INT_EN | RX_MULTI_EN | rafales DMA | RX_EARLY_OFF,
            // + diffusion, multicast, notre MAC.
            outl(io + RX_CONFIG, (1 << 15) | (1 << 14) | (7 << 8) | (1 << 11) | 0x0E);
            outl(io + MAR0, 0xFFFF_FFFF);
            outl(io + MAR0 + 4, 0xFFFF_FFFF);
            outw(io + INTR_MASK, 0); // scrutation, pas d'interruptions
            outw(io + INTR_STATUS, 0xFFFF);
        }

        Ok(Self { pci: addr, io, mac, rx_ring, tx_ring, rx_buf, tx_buf, rx_i: 0, tx_i: 0, rx_count: 0, tx_count: 0, tx_stalls: 0, tx_resets: 0, xid })
    }

    pub fn link(&self) -> Link {
        let s = unsafe { inb(self.io + PHY_STATUS) };
        let mbps = if s & 0x10 != 0 { 1000 } else if s & 0x08 != 0 { 100 } else if s & 0x04 != 0 { 10 } else { 0 };
        Link { up: s & 0x02 != 0, mbps, full_duplex: s & 0x01 != 0 }
    }

    pub fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        if frame.len() > 1514 {
            return Err("trame trop longue");
        }
        let i = self.tx_i;
        let d = desc(self.tx_ring, i);
        if !wait(20_000, || unsafe { d.read_volatile() } & OWN == 0) {
            // Émission bloquée : on relance la file, puis on la réinitialise.
            self.tx_stalls += 1;
            unsafe { outb(self.io + TX_POLL, 0x40) };
            if !wait(20_000, || unsafe { d.read_volatile() } & OWN == 0) {
                self.reset_tx();
            }
        }
        let i = self.tx_i;
        let d = desc(self.tx_ring, i);
        let len = frame.len().max(60); // taille minimale Ethernet (sans CRC)
        let buf = pmm::phys_to_virt(self.tx_buf[i]);
        unsafe {
            core::ptr::copy_nonoverlapping(frame.as_ptr(), buf, frame.len());
            core::ptr::write_bytes(buf.add(frame.len()), 0, len - frame.len());
            let eor = if i == TX_N - 1 { EOR } else { 0 };
            set_desc(d, OWN | eor | FS | LS | len as u32, self.tx_buf[i]);
            fence(Ordering::SeqCst);
            outb(self.io + TX_POLL, 0x40); // file normale
        }
        self.tx_i = (i + 1) % TX_N;
        self.tx_count += 1;
        Ok(())
    }

    /// Réinitialise l'anneau d'émission (descripteurs rendus au pilote, index à 0).
    fn reset_tx(&mut self) {
        self.tx_resets += 1;
        unsafe {
            outb(self.io + CHIP_CMD, 0x08); // RE seul : émission arrêtée
            for i in 0..TX_N {
                desc(self.tx_ring, i).write_volatile(if i == TX_N - 1 { EOR } else { 0 });
            }
            fence(Ordering::SeqCst);
            outl(self.io + TX_DESC, self.tx_ring as u32);
            outl(self.io + TX_DESC + 4, (self.tx_ring >> 32) as u32);
            outb(self.io + CHIP_CMD, 0x0C); // RE | TE
        }
        self.tx_i = 0;
    }

    /// Attend que toutes les trames en file soient parties.
    pub fn flush_tx(&self) {
        let t = cpu::now_us();
        while (0..TX_N).any(|i| unsafe { desc(self.tx_ring, i).read_volatile() } & OWN != 0) {
            if cpu::now_us() - t > 100_000 {
                return;
            }
        }
    }

    /// Copie la prochaine trame reçue dans `out`, renvoie sa taille.
    pub fn recv(&mut self, out: &mut [u8]) -> Option<usize> {
        loop {
            let i = self.rx_i;
            let d = desc(self.rx_ring, i);
            let opts1 = unsafe { d.read_volatile() };
            if opts1 & OWN != 0 {
                return None;
            }
            fence(Ordering::SeqCst);
            let ok = opts1 & FS != 0 && opts1 & LS != 0 && opts1 & (1 << 21) == 0;
            let len = ((opts1 & 0x3FFF) as usize).saturating_sub(4); // sans le CRC
            let n = len.min(out.len());
            if ok {
                unsafe { core::ptr::copy_nonoverlapping(pmm::phys_to_virt(self.rx_buf[i]), out.as_mut_ptr(), n) };
            }
            let eor = if i == RX_N - 1 { EOR } else { 0 };
            unsafe { set_desc(d, OWN | eor | BUF as u32, self.rx_buf[i]) };
            self.rx_i = (i + 1) % RX_N;
            if ok {
                self.rx_count += 1;
                return Some(n);
            }
        }
    }

    /// Lit et acquitte les événements de la carte ; renvoie vrai si la file de
    /// réception a débordé (RDU 0x10 ou débordement FIFO 0x40).
    pub fn acquitter(&mut self) -> bool {
        let isr = unsafe { inw(self.io + INTR_STATUS) };
        if isr != 0 {
            unsafe { outw(self.io + INTR_STATUS, isr) };
        }
        isr & 0x50 != 0
    }

    /// Diagnostic : (IntrStatus, ChipCmd, MISC, MCU).
    pub fn regs(&self) -> (u16, u8, u32, u8) {
        unsafe { (inw(self.io + INTR_STATUS), inb(self.io + CHIP_CMD), inl(self.io + MISC), inb(self.io + MCU)) }
    }

    /// Le dernier descripteur émis a-t-il été rendu par la carte (trame partie) ?
    pub fn last_tx_done(&self) -> bool {
        let i = (self.tx_i + TX_N - 1) % TX_N;
        (unsafe { desc(self.tx_ring, i).read_volatile() } & OWN) == 0
    }
}
