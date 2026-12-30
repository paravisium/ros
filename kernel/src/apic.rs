//! x2APIC local (accès par MSR, sans MMIO) et timer en mode TSC-deadline.
//!
//! Le timer est réarmé à partir de l'échéance précédente (pas de dérive) et
//! chaque interruption mesure sa latence : TSC à l'entrée du gestionnaire −
//! échéance programmée.

use crate::arch::{inb, msr, outb, rdmsr, rdtsc, wrmsr};
use crate::smp;
use core::sync::atomic::{AtomicU64, Ordering};

pub const TIMER_VECTOR: u8 = 0x30;
pub const SPURIOUS_VECTOR: u8 = 0xFF;
pub const RESCHED_VECTOR: u8 = 0x31;
const X2APIC_ICR: u32 = 0x830;
pub const PIC_BASE: u8 = 0xE0; // PIC 8259 déplacé ici puis masqué

/// Période du timer en cycles TSC.
pub static PERIOD: AtomicU64 = AtomicU64::new(0);

/// Masque définitivement le PIC 8259 hérité (après l'avoir déplacé hors des exceptions).
pub fn disable_pic() {
    unsafe {
        let io_wait = || outb(0x80, 0);
        outb(0x20, 0x11);
        io_wait();
        outb(0xA0, 0x11);
        io_wait();
        outb(0x21, PIC_BASE);
        io_wait();
        outb(0xA1, PIC_BASE + 8);
        io_wait();
        outb(0x21, 4);
        io_wait();
        outb(0xA1, 2);
        io_wait();
        outb(0x21, 1);
        io_wait();
        outb(0xA1, 1);
        io_wait();
        outb(0x21, 0xFF);
        outb(0xA1, 0xFF);
        let _ = inb(0x21);
    }
}

/// Active le x2APIC du cœur courant et configure le timer TSC-deadline.
pub fn init_cpu() {
    unsafe {
        wrmsr(msr::APIC_BASE, rdmsr(msr::APIC_BASE) | (1 << 11) | (1 << 10));
        wrmsr(msr::X2APIC_SVR, 0x100 | SPURIOUS_VECTOR as u64);
        wrmsr(msr::X2APIC_LVT_TIMER, (0b10 << 17) | TIMER_VECTOR as u64);
        // Intel SDM : sérialiser entre l'écriture LVT et la première échéance.
        core::arch::asm!("mfence", "lfence", options(nostack));
    }
}

/// Interruption inter-processeurs « reprogramme-toi » vers le cœur d'ID x2APIC `dest`.
pub fn send_resched(dest: u32) {
    unsafe { wrmsr(X2APIC_ICR, ((dest as u64) << 32) | RESCHED_VECTOR as u64) };
}

pub fn id() -> u32 {
    unsafe { rdmsr(msr::X2APIC_ID) as u32 }
}

#[inline(always)]
pub fn eoi() {
    unsafe { wrmsr(msr::X2APIC_EOI, 0) }
}

/// Démarre le timer périodique du cœur courant.
pub fn start_timer() {
    let dl = rdtsc() + PERIOD.load(Ordering::Relaxed);
    smp::this().deadline.store(dl, Ordering::Relaxed);
    unsafe { wrmsr(msr::TSC_DEADLINE, dl) };
}

pub fn stop_timer() {
    unsafe { wrmsr(msr::TSC_DEADLINE, 0) };
}

pub fn on_timer() {
    let now = rdtsc();
    let c = smp::this();
    let dl = c.deadline.load(Ordering::Relaxed);
    let lat = now.saturating_sub(dl);
    c.ticks.fetch_add(1, Ordering::Relaxed);
    c.lat_sum.fetch_add(lat, Ordering::Relaxed);
    c.lat_max.fetch_max(lat, Ordering::Relaxed);

    let period = PERIOD.load(Ordering::Relaxed);
    let mut next = dl + period;
    if next <= now {
        next = now + period; // échéances ratées : on se recale
    }
    c.deadline.store(next, Ordering::Relaxed);
    unsafe { wrmsr(msr::TSC_DEADLINE, next) };
    eoi();
    crate::sched::tick();
}
