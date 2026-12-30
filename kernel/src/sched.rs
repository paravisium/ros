//! Tâches et ordonnanceur.
//!
//! - Une file de tâches prêtes par cœur ; seul le cœur propriétaire la dépile,
//!   les autres cœurs peuvent seulement y ajouter (réveil). Pas de vol de tâches.
//! - Préemption à chaque tick du timer (1 ms), tourniquet.
//! - Chaque cœur a une tâche « idle » : son flot de démarrage, qui fait `hlt`.
//! - Commutation : seuls les registres préservés par l'ABI (rbx, rbp, r12-r15)
//!   et rsp sont sauvés ; le reste l'est déjà par l'appelant ou l'interruption.

use crate::cap::CapTable;
use crate::smp::{self, MAX_CPUS};
use crate::sync::SpinLock;
use crate::{apic, arch, cpu, gdt, paging, pmm};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicU8, Ordering};

pub const MAX_TASKS: usize = 64;
pub const NONE: u32 = u32::MAX;
const KSTACK_PAGES: u64 = 4; // 16 Kio

pub const FREE: u8 = 0;
pub const READY: u8 = 1;
pub const RUNNING: u8 = 2;
pub const BLOCKED: u8 = 3;
pub const DEAD: u8 = 4;

pub struct Task {
    pub state: AtomicU8,
    rsp: UnsafeCell<u64>,
    pub kstack_top: AtomicU64,
    pub cr3: AtomicU64,
    pub cpu: AtomicU32,
    pub name: SpinLock<&'static str>,
    pub caps: SpinLock<CapTable>,
    /// Mot de message IPC (requête entrante ou réponse).
    pub msg: AtomicU64,
    /// Appelant en attente de notre réponse (IPC), ou NONE.
    pub reply_to: AtomicU32,
    pub exit_code: AtomicI64,
    pub start_tsc: AtomicU64,
    pub exit_tsc: AtomicU64,
    pub user_entry: AtomicU64,
    pub user_stack: AtomicU64,
    /// Zone XSAVE (adresse physique) des tâches utilisateur, 0 sinon.
    pub fpu: AtomicU64,
    /// Vrai tant qu'un cœur exécute encore sur la pile de la tâche.
    pub on_cpu: AtomicBool,
    kstack: AtomicU64,
    /// Réveil programmé (TSC), 0 = aucun.
    pub wake_at: AtomicU64,
    /// Prochaine adresse du tas utilisateur (allocation de pages).
    pub heap_next: AtomicU64,
    /// Nombre de pages d'écran projetées (à retirer sans les libérer).
    pub fb_pages: AtomicU64,
    /// Zones partagées projetées (bit i = zone i).
    pub shm_mask: AtomicU32,
    /// Temps processeur consommé (cycles TSC), pour le moniteur.
    pub cpu_tsc: AtomicU64,
}
unsafe impl Sync for Task {}

/// Début de la tranche en cours sur chaque cœur (TSC).
static DEBUT_TRANCHE: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

const TASK_INIT: Task = Task {
    state: AtomicU8::new(FREE),
    rsp: UnsafeCell::new(0),
    kstack_top: AtomicU64::new(0),
    cr3: AtomicU64::new(0),
    cpu: AtomicU32::new(0),
    name: SpinLock::new(""),
    caps: SpinLock::new(CapTable::EMPTY),
    msg: AtomicU64::new(0),
    reply_to: AtomicU32::new(NONE),
    exit_code: AtomicI64::new(0),
    start_tsc: AtomicU64::new(0),
    exit_tsc: AtomicU64::new(0),
    user_entry: AtomicU64::new(0),
    user_stack: AtomicU64::new(0),
    fpu: AtomicU64::new(0),
    on_cpu: AtomicBool::new(false),
    kstack: AtomicU64::new(0),
    wake_at: AtomicU64::new(0),
    heap_next: AtomicU64::new(0),
    fb_pages: AtomicU64::new(0),
    shm_mask: AtomicU32::new(0),
    cpu_tsc: AtomicU64::new(0),
};

pub static TASKS: [Task; MAX_TASKS] = [TASK_INIT; MAX_TASKS];

struct RunQueue {
    buf: [u16; MAX_TASKS],
    head: usize,
    len: usize,
}

impl RunQueue {
    fn push(&mut self, id: usize) {
        assert!(self.len < MAX_TASKS, "file de tâches pleine");
        self.buf[(self.head + self.len) % MAX_TASKS] = id as u16;
        self.len += 1;
    }
    fn pop(&mut self) -> Option<usize> {
        if self.len == 0 {
            return None;
        }
        let id = self.buf[self.head] as usize;
        self.head = (self.head + 1) % MAX_TASKS;
        self.len -= 1;
        Some(id)
    }
}

static RQ: [SpinLock<RunQueue>; MAX_CPUS] =
    [const { SpinLock::new(RunQueue { buf: [0; MAX_TASKS], head: 0, len: 0 }) }; MAX_CPUS];
static ENABLED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    fn switch_context(old_rsp: *mut u64, new_rsp: u64);
    fn task_trampoline();
}

core::arch::global_asm!(
    ".global switch_context",
    "switch_context:",
    "push rbp",
    "push rbx",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov [rdi], rsp",
    "mov rsp, rsi",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbx",
    "pop rbp",
    "ret",
    // Première exécution d'une tâche : r12 = fonction, r13 = argument.
    ".global task_trampoline",
    "task_trampoline:",
    "call sched_finish_switch",
    "sti",
    "mov rdi, r13",
    "call r12",
    "ud2",
);

fn claim_slot() -> Option<usize> {
    TASKS.iter().position(|t| t.state.compare_exchange(FREE, BLOCKED, Ordering::AcqRel, Ordering::Relaxed).is_ok())
}

/// La tâche courante du cœur.
pub fn current() -> usize {
    smp::this().current.load(Ordering::Relaxed) as usize
}

/// Transforme le flot d'exécution courant du cœur en sa tâche « idle ».
pub fn init_cpu_idle(cpu: usize) {
    let id = claim_slot().expect("plus de tâche libre");
    TASKS[id].cpu_tsc.store(0, Ordering::Relaxed);
    let t = &TASKS[id];
    *t.name.lock() = "idle";
    t.cpu.store(cpu as u32, Ordering::Relaxed);
    t.on_cpu.store(true, Ordering::Relaxed);
    t.state.store(RUNNING, Ordering::Release);
    let c = smp::this();
    c.idle.store(id as u32, Ordering::Relaxed);
    c.current.store(id as u32, Ordering::Release);
}

pub fn enable() {
    ENABLED.store(true, Ordering::Release);
}

/// Crée une tâche noyau (à l'état bloqué) : `start` la rend exécutable.
/// `cr3 = 0` → espace d'adressage du noyau.
pub fn create(name: &'static str, entry: extern "C" fn(u64) -> !, arg: u64, cpu: usize, cr3: u64) -> usize {
    let id = claim_slot().expect("plus de tâche libre");
    let stack = pmm::alloc_contig(KSTACK_PAGES).expect("plus de mémoire (pile)");
    let top = pmm::phys_to_virt(stack) as u64 + KSTACK_PAGES * pmm::PAGE;
    let rsp = top - 7 * 8;
    // Cadre initial lu par switch_context : r15 r14 r13 r12 rbx rbp, retour.
    let frame = rsp as *mut u64;
    unsafe {
        for i in 0..6 {
            frame.add(i).write(0);
        }
        frame.add(3).write(entry as *const () as u64); // r12
        frame.add(2).write(arg); // r13
        frame.add(6).write(task_trampoline as *const () as u64);
    }
    let t = &TASKS[id];
    unsafe { *t.rsp.get() = rsp };
    t.kstack.store(stack, Ordering::Relaxed);
    *t.name.lock() = name;
    t.kstack_top.store(top, Ordering::Relaxed);
    t.cr3.store(cr3, Ordering::Relaxed);
    t.cpu.store(cpu as u32, Ordering::Relaxed);
    t.reply_to.store(NONE, Ordering::Relaxed);
    id
}

pub fn start(id: usize) {
    let t = &TASKS[id];
    t.state.store(READY, Ordering::Release);
    RQ[t.cpu.load(Ordering::Relaxed) as usize].lock().push(id);
}

pub fn spawn(name: &'static str, entry: extern "C" fn(u64) -> !, arg: u64, cpu: usize) -> usize {
    let id = create(name, entry, arg, cpu, 0);
    start(id);
    id
}

/// Réveille une tâche bloquée (depuis n'importe quel cœur).
pub fn wake(id: usize) {
    let t = &TASKS[id];
    if t.state.compare_exchange(BLOCKED, READY, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
        let target = t.cpu.load(Ordering::Relaxed) as usize;
        RQ[target].lock().push(id);
        // Autre cœur : on le prévient tout de suite au lieu d'attendre son tick.
        if target != smp::this().index.load(Ordering::Relaxed) as usize {
            apic::send_resched(smp::CPUS[target].lapic.load(Ordering::Relaxed));
        }
    }
}

/// Choisit la prochaine tâche du cœur et bascule dessus.
pub fn schedule() {
    let irq = arch::irq_save();
    let c = smp::this();
    let cpu = c.index.load(Ordering::Relaxed) as usize;
    let cur = c.current.load(Ordering::Relaxed) as usize;
    let idle = c.idle.load(Ordering::Relaxed) as usize;
    let ct = &TASKS[cur];
    // comptabilité du temps processeur de la tâche qui rend la main
    let maintenant = arch::rdtsc();
    let debut = DEBUT_TRANCHE[cpu].swap(maintenant, Ordering::Relaxed);
    if debut != 0 && maintenant > debut {
        ct.cpu_tsc.fetch_add(maintenant - debut, Ordering::Relaxed);
    }

    let next = {
        let mut rq = RQ[cpu].lock();
        if cur != idle && ct.state.load(Ordering::Acquire) == RUNNING {
            ct.state.store(READY, Ordering::Release);
            rq.push(cur);
        }
        rq.pop().unwrap_or(idle)
    };
    let nt = &TASKS[next];
    nt.state.store(RUNNING, Ordering::Release);
    if next != cur {
        c.current.store(next as u32, Ordering::Release);
        let top = nt.kstack_top.load(Ordering::Relaxed);
        if top != 0 {
            gdt::set_rsp0(cpu, top);
            c.kstack_top.store(top, Ordering::Relaxed);
        }
        let mut cr3 = nt.cr3.load(Ordering::Relaxed);
        if cr3 == 0 {
            cr3 = paging::KERNEL_CR3.load(Ordering::Relaxed);
        }
        if cr3 != arch::cr3() {
            unsafe { arch::set_cr3(cr3) };
        }
        fpu_switch(c, ct, nt);
        nt.on_cpu.store(true, Ordering::Relaxed);
        c.prev.store(cur as u32, Ordering::Relaxed);
        unsafe { switch_context(ct.rsp.get(), *nt.rsp.get()) };
        finish_switch();
    }
    arch::irq_restore(irq);
}

/// Zone XSAVE « état initial » : en-tête nul (XSTATE_BV = 0), FCW et MXCSR par défaut.
#[repr(C, align(64))]
struct FpuArea([u8; 576]);
static INIT_FPU: FpuArea = {
    let mut a = [0u8; 576];
    a[0] = 0x7F; // FCW = 0x037F
    a[1] = 0x03;
    a[24] = 0x80; // MXCSR = 0x1F80
    a[25] = 0x1F;
    FpuArea(a)
};

/// Échange de l'état FPU/SSE/AVX. Le noyau n'y touche jamais.
///
/// La FPU est un droit accordé au lancement d'un programme (`fpu != 0`) :
/// - entrée d'une tâche FPU : CR0.TS levé, restauration de son état ;
/// - sortie d'une tâche FPU : sauvegarde (XSAVEOPT n'écrit que le modifié) ;
/// - entrée d'une tâche sans FPU : registres remis à l'état initial s'ils
///   contiennent encore l'état d'une autre tâche, puis CR0.TS armé : toute
///   instruction FPU la fait tuer (#NM). Elle ne peut ni lire ni laisser de trace.
/// Entre deux tâches sans FPU (cas de l'IPC), aucun coût.
fn fpu_switch(c: &smp::PerCpu, ct: &Task, nt: &Task) {
    let (fo, fi) = (ct.fpu.load(Ordering::Relaxed), nt.fpu.load(Ordering::Relaxed));
    if fo != 0 {
        if cpu::HAS_XSAVEOPT.load(Ordering::Relaxed) {
            unsafe { arch::xsaveopt(pmm::phys_to_virt(fo)) };
        } else {
            unsafe { arch::xsave(pmm::phys_to_virt(fo)) };
        }
    }
    if fi != 0 {
        if c.fpu_ts.load(Ordering::Relaxed) {
            unsafe { core::arch::asm!("clts", options(nomem, nostack)) };
            c.fpu_ts.store(false, Ordering::Relaxed);
        }
        unsafe { arch::xrstor(pmm::phys_to_virt(fi)) };
        c.fpu_dirty.store(true, Ordering::Relaxed);
    } else if nt.cr3.load(Ordering::Relaxed) != 0 {
        // Tâche utilisateur sans droit FPU.
        if c.fpu_dirty.load(Ordering::Relaxed) {
            unsafe { arch::xrstor(INIT_FPU.0.as_ptr()) };
            c.fpu_dirty.store(false, Ordering::Relaxed);
        }
        if !c.fpu_ts.load(Ordering::Relaxed) {
            unsafe { arch::set_cr0(arch::cr0() | (1 << 3)) };
            c.fpu_ts.store(true, Ordering::Relaxed);
        }
    }
}

/// Exécuté sur la pile de la tâche entrante : la précédente n'est plus utilisée.
fn finish_switch() {
    let prev = smp::this().prev.swap(NONE, Ordering::Relaxed);
    if prev != NONE {
        TASKS[prev as usize].on_cpu.store(false, Ordering::Release);
    }
}

#[unsafe(no_mangle)]
extern "C" fn sched_finish_switch() {
    finish_switch();
}

/// Alloue une zone XSAVE initialisée (FCW et MXCSR par défaut) pour une tâche utilisateur.
pub fn alloc_fpu() -> u64 {
    assert!(cpu::XSAVE_SIZE.load(Ordering::Relaxed) <= pmm::PAGE, "zone XSAVE trop grande");
    let p = pmm::alloc_zeroed().expect("mémoire (FPU)");
    let v = pmm::phys_to_virt(p);
    unsafe {
        (v as *mut u16).write(0x037F); // FCW : exceptions x87 masquées
        (v.add(24) as *mut u32).write(0x1F80); // MXCSR : exceptions SSE masquées
    }
    p
}

/// Libère une tâche morte (pile noyau, état FPU, espace d'adressage) et son
/// emplacement. Renvoie son code de sortie.
pub fn reap(id: usize) -> i64 {
    let t = &TASKS[id];
    while t.state.load(Ordering::Acquire) != DEAD || t.on_cpu.load(Ordering::Acquire) {
        core::hint::spin_loop();
    }
    let code = t.exit_code.load(Ordering::Relaxed);
    let stack = t.kstack.swap(0, Ordering::Relaxed);
    for i in 0..KSTACK_PAGES {
        pmm::free(stack + i * pmm::PAGE);
    }
    let fpu = t.fpu.swap(0, Ordering::Relaxed);
    if fpu != 0 {
        pmm::free(fpu);
    }
    let cr3 = t.cr3.swap(0, Ordering::Relaxed);
    let fb = t.fb_pages.swap(0, Ordering::Relaxed);
    if cr3 != 0 && fb != 0 {
        // Les pages de l'écran ne sont pas de la mémoire du programme : on les
        // retire avant de libérer son espace d'adressage.
        paging::unmap_user_no_free(cr3, crate::syscall::FB_USER_BASE, fb);
        crate::console::reclaim_screen();
    }
    let shm = t.shm_mask.swap(0, Ordering::Relaxed);
    if cr3 != 0 {
        for i in 0..crate::shm::MAX_ZONES {
            if shm & (1 << i) != 0 {
                crate::shm::unmap(i, cr3);
            }
        }
        paging::free_address_space(cr3);
    }
    t.heap_next.store(0, Ordering::Relaxed);
    *t.caps.lock() = CapTable::EMPTY;
    crate::tcp::liberer_tache(id);
    t.kstack_top.store(0, Ordering::Relaxed);
    t.wake_at.store(0, Ordering::Relaxed);
    t.state.store(FREE, Ordering::Release);
    code
}

/// Appelé par le timer (interruptions masquées).
pub fn tick() {
    if ENABLED.load(Ordering::Relaxed) && smp::this().idle.load(Ordering::Relaxed) != NONE {
        wake_sleepers();
        schedule();
    }
}

/// Réveille les tâches de ce cœur dont l'échéance de sommeil est passée.
fn wake_sleepers() {
    let cpu = smp::this().index.load(Ordering::Relaxed);
    let now = arch::rdtsc();
    for (i, t) in TASKS.iter().enumerate() {
        let w = t.wake_at.load(Ordering::Relaxed);
        if w != 0 && now >= w && t.cpu.load(Ordering::Relaxed) == cpu {
            if t.wake_at.compare_exchange(w, 0, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
                wake(i);
            }
        }
    }
}

/// Endort la tâche courante pendant `ms` millisecondes (résolution : 1 tick).
pub fn sleep_ms(ms: u64) {
    let t = &TASKS[current()];
    let irq = arch::irq_save();
    t.state.store(BLOCKED, Ordering::Release);
    t.wake_at.store(arch::rdtsc() + ms * 1000 * cpu::TSC_MHZ.load(Ordering::Relaxed), Ordering::Release);
    schedule();
    arch::irq_restore(irq);
}

pub fn yield_now() {
    schedule();
}

/// Termine la tâche courante.
pub fn exit_current(code: i64) -> ! {
    let t = &TASKS[current()];
    t.exit_tsc.store(arch::rdtsc(), Ordering::Relaxed);
    t.exit_code.store(code, Ordering::Relaxed);
    t.state.store(DEAD, Ordering::Release);
    schedule();
    unreachable!("une tâche morte a été reprogrammée");
}

pub fn name(id: usize) -> &'static str {
    *TASKS[id].name.lock()
}

pub fn is_dead(id: usize) -> bool {
    TASKS[id].state.load(Ordering::Acquire) == DEAD
}
