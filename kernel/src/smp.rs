//! Multi-cœurs : données par cœur et démarrage des cœurs secondaires.
//!
//! Le cœur courant est identifié par `rdpid`, qui lit le MSR TSC_AUX (fixé par le
//! noyau à l'index du cœur). L'espace utilisateur peut lire cette valeur, mais pas
//! la modifier ; contrairement à GS, elle n'a pas à être échangée à chaque entrée
//! dans le noyau.

use crate::limine::{self, MpInfo};
use crate::{apic, arch, gdt, idt, paging, sched, syscall};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

pub const MAX_CPUS: usize = 16;
const MSR_TSC_AUX: u32 = 0xC000_0103;

#[repr(C)]
pub struct PerCpu {
    /// Haut de la pile noyau de la tâche courante (utilisé par l'entrée syscall).
    pub kstack_top: AtomicU64,
    /// Sauvegarde temporaire du rsp utilisateur à l'entrée syscall.
    pub user_rsp: AtomicU64,
    pub index: AtomicU32,
    pub lapic: AtomicU32,
    pub current: AtomicU32,
    pub idle: AtomicU32,
    /// Tâche que ce cœur vient de quitter (pour savoir quand elle est libérable).
    pub prev: AtomicU32,
    /// Les registres FPU contiennent l'état d'une tâche (à effacer avant une tâche sans FPU).
    pub fpu_dirty: AtomicBool,
    /// CR0.TS est armé (toute instruction FPU déclenche #NM).
    pub fpu_ts: AtomicBool,
    pub online: AtomicBool,
    pub ticks: AtomicU64,
    pub deadline: AtomicU64,
    pub lat_sum: AtomicU64,
    pub lat_max: AtomicU64,
}

const PERCPU_INIT: PerCpu = PerCpu {
    kstack_top: AtomicU64::new(0),
    user_rsp: AtomicU64::new(0),
    index: AtomicU32::new(0),
    lapic: AtomicU32::new(0),
    current: AtomicU32::new(sched::NONE),
    idle: AtomicU32::new(sched::NONE),
    prev: AtomicU32::new(sched::NONE),
    fpu_dirty: AtomicBool::new(false),
    fpu_ts: AtomicBool::new(false),
    online: AtomicBool::new(false),
    ticks: AtomicU64::new(0),
    deadline: AtomicU64::new(0),
    lat_sum: AtomicU64::new(0),
    lat_max: AtomicU64::new(0),
};

#[unsafe(no_mangle)]
pub static CPUS: [PerCpu; MAX_CPUS] = [PERCPU_INIT; MAX_CPUS];
pub static CPU_COUNT: AtomicU32 = AtomicU32::new(1);

/// Données du cœur courant.
#[inline(always)]
pub fn this() -> &'static PerCpu {
    let i: u64;
    unsafe { core::arch::asm!("rdpid {}", out(reg) i, options(nomem, nostack, preserves_flags)) };
    &CPUS[i as usize]
}

/// Initialisation commune à tous les cœurs.
fn init_this_cpu(index: usize) {
    unsafe { arch::wrmsr(MSR_TSC_AUX, index as u64) };
    gdt::init(index);
    idt::load();
    syscall::init_cpu();
    let c = &CPUS[index];
    c.index.store(index as u32, Ordering::Relaxed);
    apic::init_cpu();
    c.lapic.store(apic::id(), Ordering::Relaxed);
    sched::init_cpu_idle(index);
}

pub fn init_bsp() {
    init_this_cpu(0);
    CPUS[0].online.store(true, Ordering::Release);
}

/// Démarre les cœurs secondaires annoncés par Limine. Renvoie le nombre total de cœurs.
pub fn start_aps() -> usize {
    let Some(mp) = limine::MP.response() else { return 1 };
    let mut index = 1;
    for info in mp.cpus() {
        if info.lapic_id == mp.bsp_lapic_id {
            continue;
        }
        if index >= MAX_CPUS {
            break;
        }
        unsafe {
            let p = info as *const MpInfo as *mut MpInfo;
            (*p).extra_argument = index as u64;
        }
        info.goto_address.store(ap_entry as *const () as u64, Ordering::Release);
        index += 1;
    }
    CPU_COUNT.store(index as u32, Ordering::Release);
    index
}

extern "C" fn ap_entry(info: &'static MpInfo) -> ! {
    let index = info.extra_argument as usize;
    unsafe { arch::set_cr3(paging::KERNEL_CR3.load(Ordering::Acquire)) };
    paging::harden_cpu();
    init_this_cpu(index);
    CPUS[index].online.store(true, Ordering::Release);
    apic::start_timer();
    loop {
        arch::wait_irq(); // tâche idle du cœur
    }
}
