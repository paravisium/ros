//! Contrôleur USB xHCI (USB 2/3), en scrutation.
//!
//! Étapes : reprise au firmware, réinitialisation, anneaux de commandes et
//! d'événements, puis pour chaque port racine connecté : reset du port, Enable
//! Slot, Address Device, lecture des descripteurs. Les claviers HID « boot »
//! sont configurés (Configure Endpoint) et lus par leur point d'accès interruption.
//! Pas encore de hubs : seuls les périphériques branchés directement sont vus.

use crate::{cpu, kprintln, paging, pci, pmm};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};

const TRBS: usize = 256;

// Types de TRB
const TRB_NORMAL: u32 = 1;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_CONFIGURE_EP: u32 = 12;
const TRB_EVALUATE_CTX: u32 = 13;
const EV_TRANSFER: u32 = 32;
const EV_CMD_COMPLETE: u32 = 33;
const EV_PORT_CHANGE: u32 = 34;

const CC_SUCCESS: u32 = 1;
const CC_SHORT: u32 = 13;

// PORTSC
const PORT_CCS: u32 = 1 << 0;
const PORT_PED: u32 = 1 << 1;
const PORT_PR: u32 = 1 << 4;
const PORT_PP: u32 = 1 << 9;
const PORT_PRC: u32 = 1 << 21;
const PORT_RW1C: u32 = 0x00FE_0000; // CSC..CEC

fn rd(b: *mut u8, o: usize) -> u32 {
    unsafe { read_volatile(b.add(o) as *const u32) }
}
fn wr(b: *mut u8, o: usize, v: u32) {
    unsafe { write_volatile(b.add(o) as *mut u32, v) }
}
fn wr64(b: *mut u8, o: usize, v: u64) {
    wr(b, o, v as u32);
    wr(b, o + 4, (v >> 32) as u32);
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
fn sleep_ms(ms: u64) {
    let t = cpu::now_us();
    while cpu::now_us() - t < ms * 1000 {}
}

/// Anneau de TRB (commandes ou transferts) : 255 TRB + un TRB « lien » vers le début.
struct Ring {
    phys: u64,
    idx: usize,
    cycle: u32,
}

impl Ring {
    fn new() -> Option<Self> {
        Some(Self { phys: pmm::alloc_zeroed()?, idx: 0, cycle: 1 })
    }
    fn trb(&self, i: usize) -> *mut u32 {
        unsafe { (pmm::phys_to_virt(self.phys) as *mut u32).add(4 * i) }
    }
    /// Ajoute un TRB et renvoie son adresse physique.
    fn push(&mut self, d0: u32, d1: u32, d2: u32, d3: u32) -> u64 {
        let t = self.trb(self.idx);
        let addr = self.phys + 16 * self.idx as u64;
        unsafe {
            write_volatile(t, d0);
            write_volatile(t.add(1), d1);
            write_volatile(t.add(2), d2);
            fence(Ordering::SeqCst);
            write_volatile(t.add(3), (d3 & !1) | self.cycle);
        }
        self.idx += 1;
        if self.idx == TRBS - 1 {
            let l = self.trb(self.idx);
            unsafe {
                write_volatile(l, self.phys as u32);
                write_volatile(l.add(1), (self.phys >> 32) as u32);
                write_volatile(l.add(2), 0);
                fence(Ordering::SeqCst);
                write_volatile(l.add(3), (TRB_LINK << 10) | (1 << 1) | self.cycle); // TC
            }
            self.idx = 0;
            self.cycle ^= 1;
        }
        addr
    }
}

pub struct Xhci {
    op: *mut u8,
    rt: *mut u8,
    db: *mut u8,
    ports: usize,
    csz: usize, // taille d'un contexte : 32 ou 64 octets
    dcbaa: u64,
    cmd: Ring,
    ev_seg: u64,
    ev_idx: usize,
    ev_cycle: u32,
}

struct Device {
    slot: u8,
    port: usize,
    speed: u32,
    ep0: Ring,
    in_ctx: u64,
    buf: u64,
}

#[derive(Clone, Copy, PartialEq)]
pub enum HidKind {
    Keyboard,
    Mouse,
}

/// Périphérique HID « boot » configuré (clavier ou souris).
pub struct Hid {
    kind: HidKind,
    port: usize,
    slot: u8,
    dci: u32,
    ring: Ring,
    buf: u64,
    last: [u8; 8],
}

pub const MAX_HID: usize = 4;

impl Xhci {
    fn ctx(&self, base: u64, i: usize) -> *mut u32 {
        (pmm::phys_to_virt(base) as usize + i * self.csz) as *mut u32
    }

    fn ring_db(&self, slot: u8, target: u32) {
        fence(Ordering::SeqCst);
        wr(self.db, 4 * slot as usize, target);
    }

    /// Prochain événement (ou None après `max_us`).
    fn event(&mut self, max_us: u64) -> Option<[u32; 4]> {
        let t0 = cpu::now_us();
        loop {
            let t = unsafe { (pmm::phys_to_virt(self.ev_seg) as *const u32).add(4 * self.ev_idx) };
            let d3 = unsafe { read_volatile(t.add(3)) };
            if d3 & 1 == self.ev_cycle {
                fence(Ordering::SeqCst);
                let e = unsafe { [read_volatile(t), read_volatile(t.add(1)), read_volatile(t.add(2)), d3] };
                self.ev_idx += 1;
                if self.ev_idx == TRBS {
                    self.ev_idx = 0;
                    self.ev_cycle ^= 1;
                }
                // ERDP + EHB
                wr64(self.rt, 0x20 + 0x18, (self.ev_seg + 16 * self.ev_idx as u64) | (1 << 3));
                return Some(e);
            }
            if cpu::now_us() - t0 > max_us {
                return None;
            }
        }
    }

    /// Envoie une commande et attend sa complétion : (code, slot).
    fn command(&mut self, d0: u32, d1: u32, d2: u32, d3: u32) -> Result<u8, u32> {
        let addr = self.cmd.push(d0, d1, d2, d3);
        self.ring_db(0, 0);
        let t0 = cpu::now_us();
        while cpu::now_us() - t0 < 500_000 {
            if let Some(e) = self.event(500_000) {
                let ty = (e[3] >> 10) & 0x3F;
                let ptr = e[0] as u64 | (e[1] as u64) << 32;
                if ty == EV_CMD_COMPLETE && ptr == addr {
                    let cc = e[2] >> 24;
                    return if cc == CC_SUCCESS { Ok((e[3] >> 24) as u8) } else { Err(cc) };
                }
            }
        }
        Err(0)
    }

    /// Attend la fin d'un transfert sur (slot, dci) : octets non transférés.
    fn transfer_wait(&mut self, slot: u8, dci: u32, max_us: u64) -> Result<u32, u32> {
        let t0 = cpu::now_us();
        while cpu::now_us() - t0 < max_us {
            let Some(e) = self.event(max_us) else { break };
            let ty = (e[3] >> 10) & 0x3F;
            if ty == EV_TRANSFER && (e[3] >> 24) as u8 == slot && (e[3] >> 16) & 0x1F == dci {
                let cc = e[2] >> 24;
                return if cc == CC_SUCCESS || cc == CC_SHORT { Ok(e[2] & 0xFF_FFFF) } else { Err(cc) };
            }
        }
        Err(0)
    }

    /// Requête de contrôle sur EP0. `len` > 0 → données entrantes dans dev.buf.
    fn control(&mut self, d: &mut Device, req_type: u8, req: u8, value: u16, index: u16, len: u16) -> Result<usize, u32> {
        let trt = if len == 0 { 0 } else if req_type & 0x80 != 0 { 3 } else { 2 };
        d.ep0.push(
            req_type as u32 | (req as u32) << 8 | (value as u32) << 16,
            index as u32 | (len as u32) << 16,
            8,
            (TRB_SETUP << 10) | (1 << 6) | (trt << 16),
        );
        if len > 0 {
            d.ep0.push(d.buf as u32, (d.buf >> 32) as u32, len as u32, (TRB_DATA << 10) | (1 << 16));
        }
        let status_in = len == 0 || req_type & 0x80 == 0;
        d.ep0.push(0, 0, 0, (TRB_STATUS << 10) | (1 << 5) | if status_in { 1 << 16 } else { 0 });
        self.ring_db(d.slot, 1);
        let left = self.transfer_wait(d.slot, 1, 1_000_000)?;
        Ok(len as usize - left.min(len as u32) as usize)
    }

    fn reset_port(&self, i: usize) -> bool {
        let o = 0x400 + 0x10 * i;
        let sc = rd(self.op, o);
        if sc & PORT_PED != 0 {
            return true; // USB 3 : activé après l'entraînement du lien
        }
        wr(self.op, o, (sc & !(PORT_PED | PORT_RW1C)) | PORT_PR);
        let ok = wait(500_000, || rd(self.op, o) & PORT_PRC != 0);
        let sc = rd(self.op, o);
        wr(self.op, o, (sc & !(PORT_PED | PORT_RW1C)) | PORT_PRC);
        sleep_ms(20); // temps de récupération après reset (spécification USB)
        ok && rd(self.op, o) & PORT_PED != 0
    }

    /// Enable Slot + Address Device sur un port racine.
    fn address(&mut self, port: usize) -> Result<Device, &'static str> {
        let speed = (rd(self.op, 0x400 + 0x10 * port) >> 10) & 0xF;
        let slot = self.command(0, 0, 0, TRB_ENABLE_SLOT << 10).map_err(|_| "Enable Slot refusé")?;
        let out = pmm::alloc_zeroed().ok_or("mémoire")?;
        unsafe { (pmm::phys_to_virt(self.dcbaa) as *mut u64).add(slot as usize).write_volatile(out) };
        let in_ctx = pmm::alloc_zeroed().ok_or("mémoire")?;
        let ep0 = Ring::new().ok_or("mémoire")?;
        let mps0 = match speed {
            4.. => 512,
            3 => 64,
            _ => 8,
        };
        unsafe {
            write_volatile(self.ctx(in_ctx, 0).add(1), 0b11); // ajouter slot + EP0
            let s = self.ctx(in_ctx, 1);
            write_volatile(s, (speed << 20) | (1 << 27));
            write_volatile(s.add(1), ((port + 1) as u32) << 16);
            let e = self.ctx(in_ctx, 2);
            write_volatile(e.add(1), (3 << 1) | (4 << 3) | (mps0 << 16)); // CErr=3, contrôle
            write_volatile(e.add(2), ep0.phys as u32 | 1);
            write_volatile(e.add(3), (ep0.phys >> 32) as u32);
            write_volatile(e.add(4), 8);
        }
        self.command(in_ctx as u32, (in_ctx >> 32) as u32, 0, (TRB_ADDRESS_DEVICE << 10) | (slot as u32) << 24)
            .map_err(|_| "Address Device refusé")?;
        let buf = pmm::alloc_zeroed().ok_or("mémoire")?;
        let mut d = Device { slot, port, speed, ep0, in_ctx, buf };

        // Taille réelle des paquets EP0 (8 premiers octets du descripteur).
        self.control(&mut d, 0x80, 6, 0x0100, 0, 8).map_err(|_| "descripteur illisible")?;
        let real = unsafe { *pmm::phys_to_virt(buf).add(7) } as u32;
        let real = if speed >= 4 { 1 << real } else { real };
        if real != mps0 && real > 0 {
            unsafe {
                core::ptr::write_bytes(pmm::phys_to_virt(in_ctx), 0, pmm::PAGE as usize);
                write_volatile(self.ctx(in_ctx, 0).add(1), 0b10); // EP0 seulement
                let e = self.ctx(in_ctx, 2);
                write_volatile(e.add(1), (3 << 1) | (4 << 3) | (real << 16));
            }
            self.command(in_ctx as u32, (in_ctx >> 32) as u32, 0, (TRB_EVALUATE_CTX << 10) | (slot as u32) << 24)
                .map_err(|_| "Evaluate Context refusé")?;
        }
        Ok(d)
    }

    fn string(&mut self, d: &mut Device, idx: u8, out: &mut [u8; 48]) -> usize {
        if idx == 0 || self.control(d, 0x80, 6, 0x0300 | idx as u16, 0x0409, 255).is_err() {
            return 0;
        }
        let v = pmm::phys_to_virt(d.buf);
        let len = (unsafe { *v } as usize).min(2 + 2 * out.len());
        let mut n = 0;
        for i in (2..len).step_by(2) {
            let c = unsafe { (v.add(i) as *const u16).read_unaligned() };
            out[n] = if (0x20..0x7F).contains(&c) { c as u8 } else { b'?' };
            n += 1;
        }
        n
    }

    /// Configure une interface HID boot : SET_PROTOCOL(boot), SET_IDLE, puis
    /// Configure Endpoint pour son point d'accès interruption. `max_dci` : plus
    /// grand point d'accès qui sera configuré sur ce périphérique.
    #[allow(clippy::too_many_arguments)]
    fn setup_hid(&mut self, d: &mut Device, kind: HidKind, iface: u8, ep: u8, mps: u16, interval: u8, max_dci: u32) -> Result<Hid, &'static str> {
        self.control(d, 0x21, 0x0B, 0, iface as u16, 0).map_err(|_| "SET_PROTOCOL")?;
        let _ = self.control(d, 0x21, 0x0A, 0, iface as u16, 0); // SET_IDLE (facultatif)

        let dci = (ep as u32 & 0xF) * 2 + 1; // point d'accès IN
        let ring = Ring::new().ok_or("mémoire")?;
        let xi = if d.speed >= 3 {
            (interval.clamp(1, 16) - 1) as u32
        } else {
            let f = (interval.max(1) as u32) * 8; // trames de 1 ms → microtrames
            (31 - f.leading_zeros()).clamp(3, 10)
        };
        let in_ctx = d.in_ctx;
        unsafe {
            core::ptr::write_bytes(pmm::phys_to_virt(in_ctx), 0, pmm::PAGE as usize);
            write_volatile(self.ctx(in_ctx, 0).add(1), 1 | (1 << dci));
            let s = self.ctx(in_ctx, 1);
            write_volatile(s, (d.speed << 20) | (max_dci.max(dci) << 27));
            write_volatile(s.add(1), ((d.port + 1) as u32) << 16);
            let e = self.ctx(in_ctx, 1 + dci as usize);
            write_volatile(e, xi << 16);
            write_volatile(e.add(1), (3 << 1) | (7 << 3) | ((mps as u32) << 16)); // interruption IN
            write_volatile(e.add(2), ring.phys as u32 | 1);
            write_volatile(e.add(3), (ring.phys >> 32) as u32);
            write_volatile(e.add(4), 8 | ((mps as u32) << 16));
        }
        self.command(in_ctx as u32, (in_ctx >> 32) as u32, 0, (TRB_CONFIGURE_EP << 10) | (d.slot as u32) << 24)
            .map_err(|_| "Configure Endpoint refusé")?;
        let buf = pmm::alloc_zeroed().ok_or("mémoire")?;
        let mut k = Hid { kind, port: d.port, slot: d.slot, dci, ring, buf, last: [0; 8] };
        self.queue_report(&mut k);
        Ok(k)
    }

    fn queue_report(&mut self, k: &mut Hid) {
        k.ring.push(k.buf as u32, (k.buf >> 32) as u32, 8, (TRB_NORMAL << 10) | (1 << 5) | (1 << 2));
        self.ring_db(k.slot, k.dci);
    }

    /// Traite les événements en attente : touches → tampon clavier + file
    /// d'entrées ; mouvements de souris → file d'entrées.
    /// Renvoie vrai si un port a changé d'état (branchement / débranchement).
    pub fn poll(&mut self, hids: &mut [Option<Hid>; MAX_HID]) -> bool {
        let mut port_change = false;
        while let Some(e) = self.event(0) {
            let ty = (e[3] >> 10) & 0x3F;
            if ty == EV_PORT_CHANGE {
                port_change = true;
                continue;
            }
            if ty != EV_TRANSFER {
                continue;
            }
            let (slot, dci) = ((e[3] >> 24) as u8, (e[3] >> 16) & 0x1F);
            let Some(k) = hids.iter_mut().flatten().find(|h| h.slot == slot && h.dci == dci) else { continue };
            if e[2] >> 24 != CC_SUCCESS && e[2] >> 24 != CC_SHORT {
                continue; // périphérique retiré ou erreur : la prochaine analyse des ports tranchera
            }
            let r: [u8; 8] = unsafe { core::ptr::read_volatile(pmm::phys_to_virt(k.buf) as *const [u8; 8]) };
            match k.kind {
                HidKind::Keyboard => {
                    for &code in &r[2..8] {
                        if code >= 4 && !k.last[2..8].contains(&code) {
                            if let Some(c) = crate::keymap::azerty(code, r[0]) {
                                crate::kbd::push(c);
                                crate::input::push(crate::input::Event::key(c));
                            }
                        }
                    }
                }
                HidKind::Mouse => {
                    // Molette : 4e octet, si la souris l'envoie en mode « boot ».
                    let lus = 8 - (e[2] & 0xFF_FFFF).min(8);
                    let molette = if lus >= 4 { r[3] as i8 } else { 0 };
                    crate::input::push(crate::input::Event::mouse(r[0], r[1] as i8, r[2] as i8, molette));
                }
            }
            k.last = r;
            self.queue_report(k);
        }
        port_change
    }
}

/// Initialise le contrôleur et énumère les périphériques déjà branchés.
pub fn init() -> Option<Usb> {
    let (found, n) = pci::find_class::<2>(0x0C, 0x03);
    let a = (0..n).map(|i| found[i]).find(|a| (a.read32(0x08) >> 8) as u8 == 0x30)?;
    a.enable();
    let bar = a.mem_bar(0)?;
    let cap = paging::map_mmio(bar, 0x10000);
    let caplen = rd(cap, 0) & 0xFF;
    let hcs1 = rd(cap, 0x04);
    let hcs2 = rd(cap, 0x08);
    let hcc1 = rd(cap, 0x10);
    let op = unsafe { cap.add(caplen as usize) };
    let rt = unsafe { cap.add((rd(cap, 0x18) & !0x1F) as usize) };
    let db = unsafe { cap.add((rd(cap, 0x14) & !0x3) as usize) };
    let max_slots = (hcs1 & 0xFF).min(32);
    let ports = (hcs1 >> 24) as usize;
    kprintln!("USB          : contrôleur {:02x}:{:02x}.{} BAR {:#x}, reprise au firmware…", a.bus, a.dev, a.func, bar);

    // 1. Reprise au firmware (capacité étendue « USB Legacy Support »).
    let mut x = ((hcc1 >> 16) << 2) as usize;
    while x != 0 {
        let v = rd(cap, x);
        if v & 0xFF == 1 {
            wr(cap, x, v | (1 << 24));
            wait(1_000_000, || rd(cap, x) & (1 << 16) == 0);
            wr(cap, x + 4, rd(cap, x + 4) & 0xFFFF_0000 & !0x1F); // SMI désactivées
        }
        let next = ((v >> 8) & 0xFF) as usize;
        x = if next == 0 { 0 } else { x + next * 4 };
    }

    kprintln!("USB          : réinitialisation…");
    // 2. Arrêt puis réinitialisation.
    wr(op, 0x00, rd(op, 0x00) & !1);
    wait(100_000, || rd(op, 0x04) & 1 != 0);
    wr(op, 0x00, rd(op, 0x00) | 2);
    if !wait(1_000_000, || rd(op, 0x00) & 2 == 0 && rd(op, 0x04) & (1 << 11) == 0) {
        kprintln!("USB          : réinitialisation du contrôleur expirée");
        return None;
    }
    wr(op, 0x38, max_slots);

    // 3. Contextes, tampons de travail, anneaux.
    let dcbaa = pmm::alloc_zeroed()?;
    let scratch = ((hcs2 >> 27) & 0x1F) | (((hcs2 >> 21) & 0x1F) << 5);
    if scratch > 0 {
        let arr = pmm::alloc_zeroed()?;
        for i in 0..scratch.min(512) as usize {
            let p = pmm::alloc_zeroed()?;
            unsafe { (pmm::phys_to_virt(arr) as *mut u64).add(i).write(p) };
        }
        unsafe { (pmm::phys_to_virt(dcbaa) as *mut u64).write(arr) };
    }
    wr64(op, 0x30, dcbaa);
    let cmd = Ring::new()?;
    wr64(op, 0x18, cmd.phys | 1);
    let ev_seg = pmm::alloc_zeroed()?;
    let erst = pmm::alloc_zeroed()?;
    unsafe {
        let e = pmm::phys_to_virt(erst) as *mut u64;
        e.write(ev_seg);
        (e.add(1) as *mut u32).write(TRBS as u32);
    }
    let ir = 0x20;
    wr(rt, ir + 0x08, 1);
    wr64(rt, ir + 0x18, ev_seg);
    wr64(rt, ir + 0x10, erst);
    wr(op, 0x00, rd(op, 0x00) | 1); // démarrage
    wait(100_000, || rd(op, 0x04) & 1 == 0);

    let hc = Xhci { op, rt, db, ports, csz: if hcc1 & (1 << 2) != 0 { 64 } else { 32 }, dcbaa, cmd, ev_seg, ev_idx: 0, ev_cycle: 1 };
    kprintln!(
        "USB          : xHCI {:04x}:{:04x} v{:x}.{:02x}, {} ports, {} emplacements",
        a.vendor_device().0,
        a.vendor_device().1,
        rd(cap, 0) >> 24,
        (rd(cap, 0) >> 16) & 0xFF,
        ports,
        max_slots
    );
    let mut usb = Usb { hc, hids: [const { None }; MAX_HID], seen: 0 };
    // Après la réinitialisation, les périphériques réapparaissent en quelques
    // centaines de ms : on balaie jusqu'à ce que la liste soit stable.
    let t0 = cpu::now_us();
    let mut last_change = t0;
    while cpu::now_us() - t0 < 2_000_000 && cpu::now_us() - last_change < 600_000 {
        if usb.scan() {
            last_change = cpu::now_us();
        }
        sleep_ms(50);
    }
    if !usb.has(HidKind::Keyboard) {
        kprintln!("clavier      : aucun clavier pour l'instant (branchement à chaud pris en charge)");
    }
    Some(usb)
}

/// Contrôleur USB et clavier éventuel.
pub struct Usb {
    hc: Xhci,
    hids: [Option<Hid>; MAX_HID],
    seen: u32, // ports déjà énumérés
}

impl Usb {
    fn has(&self, k: HidKind) -> bool {
        self.hids.iter().flatten().any(|h| h.kind == k)
    }

    /// Énumère les ports nouvellement connectés, oublie les ports débranchés.
    /// Renvoie vrai si quelque chose a changé.
    fn scan(&mut self) -> bool {
        let mut changed = false;
        for p in 0..self.hc.ports.min(32) {
            let o = 0x400 + 0x10 * p;
            let sc = rd(self.hc.op, o);
            if sc & PORT_RW1C != 0 {
                wr(self.hc.op, o, (sc & !PORT_PED) | (sc & PORT_RW1C)); // acquitte les changements
            }
            let connected = sc & PORT_CCS != 0 && sc & PORT_PP != 0;
            let known = self.seen & (1 << p) != 0;
            if connected && !known {
                self.seen |= 1 << p;
                changed = true;
                let (want_kb, want_mouse) = (!self.has(HidKind::Keyboard), !self.has(HidKind::Mouse));
                for h in self.hc.enumerate(p, want_kb, want_mouse).into_iter().flatten() {
                    if let Some(slot) = self.hids.iter_mut().find(|s| s.is_none()) {
                        *slot = Some(h);
                    }
                }
            } else if !connected && known {
                self.seen &= !(1 << p);
                changed = true;
                kprintln!("USB          : port {} débranché", p + 1);
                for s in self.hids.iter_mut() {
                    if s.as_ref().is_some_and(|h| h.port == p) {
                        kprintln!("{}", if s.as_ref().unwrap().kind == HidKind::Keyboard { "clavier      : retiré" } else { "souris       : retirée" });
                        *s = None;
                    }
                }
            }
        }
        changed
    }
}

impl Xhci {
    /// Énumère le périphérique d'un port ; configure et renvoie ses interfaces
    /// clavier et/ou souris (boot) demandées.
    fn enumerate(&mut self, p: usize, want_kb: bool, want_mouse: bool) -> [Option<Hid>; 2] {
        self.enumerate_inner(p, want_kb, want_mouse).unwrap_or([None, None])
    }

    fn enumerate_inner(&mut self, p: usize, want_kb: bool, want_mouse: bool) -> Option<[Option<Hid>; 2]> {
        let hc = self;
        let sc = rd(hc.op, 0x400 + 0x10 * p);
        kprintln!("  port {:>2}    : connecté (PORTSC {:#010x}), reset…", p + 1, sc);
        if !hc.reset_port(p) {
            kprintln!("  port {:>2}    : reset impossible", p + 1);
            return None;
        }
        let mut d = match hc.address(p) {
            Ok(d) => d,
            Err(e) => {
                kprintln!("  port {:>2}    : {}", p + 1, e);
                return None;
            }
        };
        hc.control(&mut d, 0x80, 6, 0x0100, 0, 18).ok()?;
        let dd: [u8; 18] = unsafe { core::ptr::read(pmm::phys_to_virt(d.buf) as *const [u8; 18]) };
        let (vid, pid) = (u16::from_le_bytes([dd[8], dd[9]]), u16::from_le_bytes([dd[10], dd[11]]));
        let mut name = [0u8; 48];
        let n = hc.string(&mut d, dd[15], &mut name);
        let speed = ["?", "12 Mb/s", "1,5 Mb/s", "480 Mb/s", "5 Gb/s", "10 Gb/s"].get(d.speed as usize).unwrap_or(&"?");
        kprintln!(
            "  port {:>2}    : {:04x}:{:04x} {} « {} »",
            p + 1,
            vid,
            pid,
            speed,
            core::str::from_utf8(&name[..n]).unwrap_or("?")
        );
        if !want_kb && !want_mouse {
            return Some([None, None]);
        }
        // Configuration : interfaces HID boot (classe 3, sous-classe 1, protocole 1 = clavier, 2 = souris).
        hc.control(&mut d, 0x80, 6, 0x0200, 0, 9).ok()?;
        let total = unsafe { (pmm::phys_to_virt(d.buf).add(2) as *const u16).read_unaligned() }.min(1024);
        hc.control(&mut d, 0x80, 6, 0x0200, 0, total).ok()?;
        let v = pmm::phys_to_virt(d.buf);
        let cfg = unsafe { *v.add(5) };
        // (genre, interface, point d'accès, taille, intervalle)
        let mut found: [Option<(HidKind, u8, u8, u16, u8)>; 2] = [None, None];
        let (mut i, mut cur): (usize, Option<(HidKind, u8)>) = (0, None);
        while i + 2 <= total as usize {
            let (len, ty) = unsafe { (*v.add(i) as usize, *v.add(i + 1)) };
            if len == 0 {
                break;
            }
            let b = |k: usize| unsafe { *v.add(i + k) };
            if ty == 4 {
                cur = match (b(5), b(6), b(7)) {
                    (3, 1, 1) if want_kb => Some((HidKind::Keyboard, b(2))),
                    (3, 1, 2) if want_mouse => Some((HidKind::Mouse, b(2))),
                    _ => None,
                };
            } else if ty == 5 && b(2) & 0x80 != 0 && b(3) & 3 == 3 {
                if let Some((kind, iface)) = cur.take() {
                    let slot = if kind == HidKind::Keyboard { 0 } else { 1 };
                    if found[slot].is_none() {
                        found[slot] = Some((kind, iface, b(2), u16::from_le_bytes([b(4), b(5)]) & 0x7FF, b(6)));
                    }
                }
            }
            i += len;
        }
        if found.iter().all(|f| f.is_none()) {
            return Some([None, None]);
        }
        hc.control(&mut d, 0x00, 9, cfg as u16, 0, 0).ok()?; // SET_CONFIGURATION
        let max_dci = found.iter().flatten().map(|f| (f.2 as u32 & 0xF) * 2 + 1).max().unwrap_or(1);
        let mut out = [None, None];
        for (k, f) in found.iter().enumerate() {
            let Some((kind, iface, ep, mps, interval)) = *f else { continue };
            match hc.setup_hid(&mut d, kind, iface, ep, mps, interval, max_dci) {
                Ok(h) => {
                    match kind {
                        HidKind::Keyboard => kprintln!("  clavier    : port {}, point d'accès {:#04x}, AZERTY", p + 1, ep),
                        HidKind::Mouse => kprintln!("  souris     : port {}, point d'accès {:#04x}", p + 1, ep),
                    }
                    out[k] = Some(h);
                }
                Err(e) => kprintln!("  HID        : configuration impossible ({})", e),
            }
        }
        Some(out)
    }
}

/// Contrôleur confié à la tâche USB.
static USB: crate::sync::Global<Option<Usb>> = crate::sync::Global::new(None);

/// Tâche noyau : touches toutes les 4 ms, ports à chaque changement et toutes les 500 ms.
extern "C" fn usb_task(_: u64) -> ! {
    // SAFETY : seule cette tâche utilise USB après son démarrage.
    let usb = unsafe { USB.get() }.as_mut().expect("USB absent");
    let mut n = 0u32;
    loop {
        let changed = usb.hc.poll(&mut usb.hids);
        n += 1;
        if changed || n % 125 == 0 {
            usb.scan();
        }
        crate::sched::sleep_ms(4);
    }
}

pub fn start_task(usb: Usb, cpu: usize) {
    unsafe { *USB.get() = Some(usb) };
    crate::sched::spawn("usb", usb_task, 0, cpu);
}
