//! Table des interruptions (IDT), partagée par tous les cœurs.

use crate::sync::Global;
use crate::{apic, arch, gdt};
use core::sync::atomic::{AtomicU64, Ordering};

#[repr(C)]
#[derive(Clone, Copy)]
struct Entry {
    off_lo: u16,
    selector: u16,
    ist: u8,
    attr: u8,
    off_mid: u16,
    off_hi: u32,
    _zero: u32,
}

impl Entry {
    const EMPTY: Self = Self { off_lo: 0, selector: 0, ist: 0, attr: 0, off_mid: 0, off_hi: 0, _zero: 0 };

    fn gate(handler: u64, ist: u8) -> Self {
        Self {
            off_lo: handler as u16,
            selector: gdt::KCODE,
            ist,
            attr: 0x8E, // présent, DPL 0, porte d'interruption 64 bits
            off_mid: (handler >> 16) as u16,
            off_hi: (handler >> 32) as u32,
            _zero: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug)]
pub struct Frame {
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

#[repr(C, packed)]
struct Idtr {
    limit: u16,
    base: u64,
}

static IDT: Global<[Entry; 256]> = Global::new([Entry::EMPTY; 256]);

/// Nombre de #BP reçus (sert au test et à la mesure du coût d'un trap).
pub static BREAKPOINTS: AtomicU64 = AtomicU64::new(0);

/// Remplit l'IDT (une seule fois, sur le BSP).
pub fn build() {
    let idt = unsafe { IDT.get() };
    let mut set = |v: u8, h: *const (), ist: u8| idt[v as usize] = Entry::gate(h as u64, ist);

    set(0, divide_error as *const (), 0);
    set(3, breakpoint as *const (), 0);
    set(6, invalid_opcode as *const (), 0);
    set(8, double_fault as *const (), gdt::IST_DOUBLE_FAULT);
    set(13, general_protection as *const (), 0);
    set(14, page_fault as *const (), 0);
    set(2, nmi as *const (), gdt::IST_NMI);
    set(7, device_na as *const (), 0);
    set(16, x87_fp as *const (), 0);
    set(18, machine_check as *const (), gdt::IST_MCE);
    set(19, simd_fp as *const (), 0);
    set(apic::TIMER_VECTOR, timer as *const (), 0);
    set(apic::RESCHED_VECTOR, resched as *const (), 0);
    set(apic::SPURIOUS_VECTOR, spurious as *const (), 0);
    set(apic::PIC_BASE + 7, spurious as *const (), 0);
    set(apic::PIC_BASE + 15, spurious as *const (), 0);
}

/// Charge l'IDT sur le cœur courant.
pub fn load() {
    let idt = unsafe { IDT.get() };
    let idtr = Idtr { limit: (core::mem::size_of::<[Entry; 256]>() - 1) as u16, base: idt.as_ptr() as u64 };
    unsafe { core::arch::asm!("lidt [{}]", in(reg) &idtr, options(readonly, nostack, preserves_flags)) };
}

/// Exception venue de l'espace utilisateur : on tue la tâche fautive seulement.
fn user_fault(name: &str, f: &Frame, addr: Option<u64>) {
    if f.cs & 3 != 3 {
        return;
    }
    let id = crate::sched::current();
    match addr {
        Some(a) => crate::kprintln!(
            "[noyau] tâche « {} » tuée : {} à rip={:#x} (adresse {:#x})",
            crate::sched::name(id),
            name,
            f.rip,
            a
        ),
        None => crate::kprintln!("[noyau] tâche « {} » tuée : {} à rip={:#x}", crate::sched::name(id), name, f.rip),
    }
    crate::sched::exit_current(-100);
}

fn fatal(name: &str, f: &Frame, code: Option<u64>) -> ! {
    // Si l'exception est survenue pendant un affichage, le verrou est pris.
    unsafe { crate::console::CONSOLE.force_unlock() };
    crate::kprintln!("\n!!! EXCEPTION CPU : {name}");
    if let Some(c) = code {
        crate::kprintln!("    code d'erreur = {c:#x}");
    }
    crate::kprintln!("    rip={:#018x} cs={:#x} rflags={:#x}", f.rip, f.cs, f.rflags);
    crate::kprintln!("    rsp={:#018x} ss={:#x}", f.rsp, f.ss);
    crate::die()
}

extern "x86-interrupt" fn divide_error(f: Frame) {
    user_fault("#DE", &f, None);
    fatal("#DE division par zéro", &f, None)
}

extern "x86-interrupt" fn breakpoint(_f: Frame) {
    BREAKPOINTS.fetch_add(1, Ordering::Relaxed);
}

extern "x86-interrupt" fn invalid_opcode(f: Frame) {
    user_fault("#UD", &f, None);
    fatal("#UD instruction invalide", &f, None)
}

extern "x86-interrupt" fn double_fault(f: Frame, code: u64) -> ! {
    fatal("#DF double faute (pile IST1)", &f, Some(code))
}

extern "x86-interrupt" fn general_protection(f: Frame, code: u64) {
    user_fault("#GP", &f, None);
    fatal("#GP protection générale", &f, Some(code))
}

extern "x86-interrupt" fn page_fault(f: Frame, code: u64) {
    user_fault("#PF défaut de page", &f, Some(arch::cr2()));
    unsafe { crate::console::CONSOLE.force_unlock() };
    crate::kprintln!("\n!!! #PF adresse fautive = {:#018x}", arch::cr2());
    fatal("#PF défaut de page", &f, Some(code))
}

extern "x86-interrupt" fn timer(_f: Frame) {
    apic::on_timer();
}

extern "x86-interrupt" fn spurious(_f: Frame) {}

/// Nombre de NMI reçues. Le gestionnaire n'affiche rien : une NMI peut survenir
/// pendant que le verrou de la console est pris.
pub static NMIS: AtomicU64 = AtomicU64::new(0);

extern "x86-interrupt" fn nmi(_f: Frame) {
    NMIS.fetch_add(1, Ordering::Relaxed);
}

extern "x86-interrupt" fn machine_check(f: Frame) -> ! {
    fatal("#MC erreur matérielle (machine check)", &f, None)
}

extern "x86-interrupt" fn device_na(f: Frame) {
    user_fault("#NM", &f, None);
    fatal("#NM FPU indisponible", &f, None)
}

extern "x86-interrupt" fn x87_fp(f: Frame) {
    user_fault("#MF exception x87", &f, None);
    fatal("#MF exception x87", &f, None)
}

extern "x86-interrupt" fn simd_fp(f: Frame) {
    user_fault("#XM exception SIMD", &f, None);
    fatal("#XM exception SIMD", &f, None)
}

extern "x86-interrupt" fn resched(_f: Frame) {
    apic::eoi();
    crate::sched::tick();
}
