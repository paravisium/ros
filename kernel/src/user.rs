//! Programmes en espace utilisateur (ring 3).
//!
//! Chaque programme a son propre espace d'adressage : la moitié basse (code à
//! 0x400000, pile sous 0x7fff_ffff_f000) lui appartient ; la moitié haute (noyau)
//! est partagée mais inaccessible depuis le ring 3 (bit U/S absent).
//!
//! Programmes de test, écrits en assembleur et intégrés au noyau (pour l'instant
//! il n'y a ni disque ni format d'exécutable) :
//! - bonjour : écrit sur la console via sa poignée, puis tente une poignée absente ;
//! - intrus  : tente de lire la mémoire du noyau → doit être tué, pas le noyau ;
//! - client / serveur : 10 000 appels IPC ;
//! - nul : appels système vides (mesure du coût d'un appel système).

use crate::cap::{Cap, CapTable};
use crate::{paging, pmm, sched};
use core::sync::atomic::Ordering;

pub const CODE_BASE: u64 = 0x40_0000;
pub const STACK_TOP: u64 = 0x7FFF_FFFF_F000;
const STACK_PAGES: u64 = 1024; // 4 Mio ; la page en dessous reste non mappée (garde)
pub const IPC_ROUNDS: u64 = 10_000;
pub const NULL_CALLS: u64 = 100_000;

core::arch::global_asm!(
    ".section .rodata.user_programs, \"a\"",
    // ---- bonjour --------------------------------------------------------
    ".global prog_hello_start", ".global prog_hello_end",
    "prog_hello_start:",
    "mov eax, 2",              // debug_write(poignée 0, msg, len)
    "xor edi, edi",
    "lea rsi, [rip + 3f]",
    "lea rdx, [rip + 4f]",
    "sub rdx, rsi",
    "syscall",
    "mov eax, 2",              // même chose avec la poignée 5, qu'il n'a pas
    "mov edi, 5",
    "lea rsi, [rip + 3f]",
    "mov edx, 8",
    "syscall",
    "mov rdi, rax",            // exit(code d'erreur reçu)
    "xor eax, eax",
    "syscall",
    "3: .ascii \"Bonjour depuis l'espace utilisateur (ring 3) !\\n\"",
    "4:",
    "prog_hello_end:",
    // ---- intrus ---------------------------------------------------------
    ".global prog_evil_start", ".global prog_evil_end",
    "prog_evil_start:",
    "movabs rax, 0xffffffff80000000", // adresse du noyau
    "mov rax, [rax]",                 // lecture interdite → #PF
    "xor edi, edi",
    "xor eax, eax",
    "syscall",                        // (jamais atteint)
    "prog_evil_end:",
    // ---- client IPC -----------------------------------------------------
    ".global prog_client_start", ".global prog_client_end",
    "prog_client_start:",
    "mov r12, {rounds}",
    "5:",
    "mov eax, 3",              // call(poignée 0, r12)
    "xor edi, edi",
    "mov rsi, r12",
    "syscall",
    "lea rbx, [r12 + 1]",      // le serveur doit répondre r12 + 1
    "cmp rax, rbx",
    "jne 6f",
    "dec r12",
    "jnz 5b",
    "xor edi, edi",            // exit(0)
    "xor eax, eax",
    "syscall",
    "6:",
    "mov edi, 1",              // exit(1) : mauvaise réponse
    "xor eax, eax",
    "syscall",
    "prog_client_end:",
    // ---- serveur IPC ----------------------------------------------------
    ".global prog_server_start", ".global prog_server_end",
    "prog_server_start:",
    "mov eax, 4",              // recv(poignée 0)
    "xor edi, edi",
    "syscall",
    "7:",
    "lea rsi, [rax + 1]",      // reply_recv(poignée 0, requête + 1)
    "mov eax, 6",
    "xor edi, edi",
    "syscall",
    "jmp 7b",
    "prog_server_end:",
    // ---- nul : appels système vides ---------------------------------------
    ".global prog_null_start", ".global prog_null_end",
    "prog_null_start:",
    "mov r12, {nulls}",
    "8:",
    "mov eax, 99",             // numéro inexistant : aller-retour noyau pur
    "syscall",
    "dec r12",
    "jnz 8b",
    "xor edi, edi",
    "xor eax, eax",
    "syscall",
    "prog_null_end:",
    // ---- fpu : remplit xmm0 et ymm1 avec sa graine (rdi), cède la main 2000 fois
    //      et vérifie à chaque fois que les registres n'ont pas été écrasés.
    ".global prog_fpu_start", ".global prog_fpu_end",
    "prog_fpu_start:",
    "mov rax, 0x1111111111111111",
    "rdtsc",                      // graine différente selon le moment du lancement
    "shl rdx, 32",
    "or rax, rdx",
    "mov r13, rax",
    "movq xmm0, r13",
    "vpbroadcastq ymm1, xmm0",    // AVX2 : 256 bits, dont la moitié haute
    "mov r12, 2000",
    "9:",
    "mov eax, 1",                 // yield
    "syscall",
    "movq rax, xmm0",
    "cmp rax, r13",
    "jne 10f",
    "vextracti128 xmm2, ymm1, 1", // moitié haute de ymm1
    "movq rax, xmm2",
    "cmp rax, r13",
    "jne 10f",
    "dec r12",
    "jnz 9b",
    "xor edi, edi",
    "xor eax, eax",
    "syscall",
    "10:",
    "mov edi, 1",
    "xor eax, eax",
    "syscall",
    "prog_fpu_end:",
    // ---- sortie immédiate (test de fuite mémoire)
    ".global prog_exit_start", ".global prog_exit_end",
    "prog_exit_start:",
    "xor edi, edi",
    "xor eax, eax",
    "syscall",
    "prog_exit_end:",
    ".section .text",
    rounds = const IPC_ROUNDS,
    nulls = const NULL_CALLS,
);

unsafe extern "C" {
    static prog_hello_start: u8;
    static prog_hello_end: u8;
    static prog_evil_start: u8;
    static prog_evil_end: u8;
    static prog_client_start: u8;
    static prog_client_end: u8;
    static prog_server_start: u8;
    static prog_server_end: u8;
    static prog_null_start: u8;
    static prog_null_end: u8;
    static prog_fpu_start: u8;
    static prog_fpu_end: u8;
    static prog_exit_start: u8;
    static prog_exit_end: u8;
}

fn slice(a: &u8, b: &u8) -> &'static [u8] {
    let (a, b) = (a as *const u8, b as *const u8);
    unsafe { core::slice::from_raw_parts(a, b as usize - a as usize) }
}

pub fn hello() -> &'static [u8] {
    unsafe { slice(&prog_hello_start, &prog_hello_end) }
}
pub fn evil() -> &'static [u8] {
    unsafe { slice(&prog_evil_start, &prog_evil_end) }
}
pub fn client() -> &'static [u8] {
    unsafe { slice(&prog_client_start, &prog_client_end) }
}
pub fn server() -> &'static [u8] {
    unsafe { slice(&prog_server_start, &prog_server_end) }
}
pub fn null() -> &'static [u8] {
    unsafe { slice(&prog_null_start, &prog_null_end) }
}

pub fn fpu() -> &'static [u8] {
    unsafe { slice(&prog_fpu_start, &prog_fpu_end) }
}
pub fn exit0() -> &'static [u8] {
    unsafe { slice(&prog_exit_start, &prog_exit_end) }
}

/// Crée un programme utilisateur avec ses capacités, sur le cœur `cpu`, et le démarre.
/// Terminal (programme Rust compilé dans userland/, intégré au noyau).
static TERMINAL: &[u8] = include_bytes!("../../userland/target/x86_64-unknown-none/release/terminal");

pub fn terminal() -> &'static [u8] {
    TERMINAL
}

/// Service distant (commandes signées reçues par le réseau).
static DISTANT: &[u8] = include_bytes!("../../userland/target/x86_64-unknown-none/release/distant");

pub fn distant() -> &'static [u8] {
    DISTANT
}

/// Bureau graphique.
static BUREAU: &[u8] = include_bytes!("../../userland/target/x86_64-unknown-none/release/bureau");

pub fn bureau() -> &'static [u8] {
    BUREAU
}

static FTERMINAL: &[u8] = include_bytes!("../../userland/target/x86_64-unknown-none/release/fterminal");
static MONITEUR: &[u8] = include_bytes!("../../userland/target/x86_64-unknown-none/release/moniteur");

pub fn fterminal() -> &'static [u8] {
    FTERMINAL
}
pub fn moniteur() -> &'static [u8] {
    MONITEUR
}

pub fn notes() -> &'static [u8] {
    include_bytes!("../../userland/target/x86_64-unknown-none/release/notes")
}

pub fn calculatrice() -> &'static [u8] {
    include_bytes!("../../userland/target/x86_64-unknown-none/release/calculatrice")
}

static SSH: &[u8] = include_bytes!("../../userland/target/x86_64-unknown-none/release/ssh");

pub fn ssh() -> &'static [u8] {
    SSH
}

static NAVIGATEUR: &[u8] = include_bytes!("../../navigateur/target/x86_64-unknown-none/release/navigateur");

pub fn navigateur() -> &'static [u8] {
    NAVIGATEUR
}

static MOTEUR_JS: &[u8] = include_bytes!("../../moteur-js/target/x86_64-ros-js/release/moteur-js");

pub fn moteur_js() -> &'static [u8] {
    MOTEUR_JS
}

/// Charge un exécutable ELF64 statique et le démarre (sans droit FPU).
pub fn spawn_elf(name: &'static str, elf: &[u8], caps: &[Cap], cpu: usize) -> Result<usize, &'static str> {
    let rd16 = |o: usize| u16::from_le_bytes([elf[o], elf[o + 1]]);
    let rd32 = |o: usize| u32::from_le_bytes(elf[o..o + 4].try_into().unwrap());
    let rd64 = |o: usize| u64::from_le_bytes(elf[o..o + 8].try_into().unwrap());
    if elf.len() < 64 || &elf[..4] != b"\x7fELF" || elf[4] != 2 || rd16(18) != 0x3E {
        return Err("pas un ELF64 x86_64");
    }
    let entry = rd64(24);
    let (phoff, phentsize, phnum) = (rd64(32) as usize, rd16(54) as usize, rd16(56) as usize);
    let pml4 = paging::new_address_space();
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        if ph + 56 > elf.len() || rd32(ph) != 1 {
            continue; // seulement PT_LOAD
        }
        let flags = rd32(ph + 4);
        let (off, vaddr, filesz, memsz) = (rd64(ph + 8) as usize, rd64(ph + 16), rd64(ph + 32), rd64(ph + 40));
        if vaddr < CODE_BASE || vaddr + memsz >= 0x0000_7000_0000_0000 || off + filesz as usize > elf.len() {
            return Err("segment hors de la zone utilisateur");
        }
        let first = vaddr & !(pmm::PAGE - 1);
        let last = (vaddr + memsz).next_multiple_of(pmm::PAGE);
        for page in (first..last).step_by(pmm::PAGE as usize) {
            let p = pmm::alloc_zeroed().ok_or("mémoire")?;
            // Part du fichier qui tombe dans cette page.
            let lo = page.max(vaddr);
            let hi = (page + pmm::PAGE).min(vaddr + filesz);
            if hi > lo {
                let src = &elf[off + (lo - vaddr) as usize..off + (hi - vaddr) as usize];
                unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), pmm::phys_to_virt(p).add((lo - page) as usize), src.len()) };
            }
            paging::map_user(pml4, page, p, flags & 2 != 0, flags & 1 != 0);
        }
    }
    for i in 0..STACK_PAGES {
        let p = pmm::alloc_zeroed().ok_or("mémoire")?;
        paging::map_user(pml4, STACK_TOP - (i + 1) * pmm::PAGE, p, true, false);
    }
    let id = sched::create(name, enter_user, 0, cpu, pml4);
    let t = &sched::TASKS[id];
    *t.caps.lock() = CapTable::from(caps);
    t.user_entry.store(entry, Ordering::Relaxed);
    t.user_stack.store(STACK_TOP, Ordering::Relaxed);
    // Les programmes Rust (navigateur, moteur JS) utilisent SSE : sans ce droit,
    // la première image JPEG ou le premier flottant tue la tâche.
    t.fpu.store(sched::alloc_fpu(), Ordering::Relaxed);
    sched::start(id);
    Ok(id)
}

/// `fpu` : droit d'utiliser FPU/SSE/AVX (sinon toute instruction FPU tue la tâche).
pub fn spawn(name: &'static str, code: &[u8], caps: &[Cap], cpu: usize, fpu: bool) -> usize {
    let pml4 = paging::new_address_space();
    for (i, chunk) in code.chunks(pmm::PAGE as usize).enumerate() {
        let p = pmm::alloc_zeroed().expect("mémoire");
        unsafe { core::ptr::copy_nonoverlapping(chunk.as_ptr(), pmm::phys_to_virt(p), chunk.len()) };
        paging::map_user(pml4, CODE_BASE + i as u64 * pmm::PAGE, p, false, true);
    }
    for i in 0..STACK_PAGES {
        let p = pmm::alloc_zeroed().expect("mémoire");
        paging::map_user(pml4, STACK_TOP - (i + 1) * pmm::PAGE, p, true, false);
    }
    let id = sched::create(name, enter_user, 0, cpu, pml4);
    let t = &sched::TASKS[id];
    *t.caps.lock() = CapTable::from(caps);
    if fpu {
        t.fpu.store(sched::alloc_fpu(), Ordering::Relaxed);
    }
    t.user_entry.store(CODE_BASE, Ordering::Relaxed);
    t.user_stack.store(STACK_TOP, Ordering::Relaxed);
    sched::start(id);
    id
}

/// Point d'entrée noyau d'une tâche utilisateur : descend en ring 3 par iretq.
extern "C" fn enter_user(_: u64) -> ! {
    let t = &sched::TASKS[sched::current()];
    let rip = t.user_entry.load(Ordering::Relaxed);
    let rsp = t.user_stack.load(Ordering::Relaxed);
    t.start_tsc.store(crate::arch::rdtsc(), Ordering::Relaxed);
    unsafe {
        core::arch::asm!(
            "cli",
            "push {ss}",       // SS utilisateur
            "push {rsp}",
            "push 0x202",      // RFLAGS : IF
            "push {cs}",       // CS utilisateur 64 bits
            "push {rip}",
            "xor eax, eax", "xor ebx, ebx", "xor ecx, ecx", "xor edx, edx",
            "xor esi, esi", "xor edi, edi", "xor ebp, ebp",
            "xor r8d, r8d", "xor r9d, r9d", "xor r10d, r10d", "xor r11d, r11d",
            "xor r12d, r12d", "xor r13d, r13d", "xor r14d, r14d", "xor r15d, r15d",
            "iretq",
            rsp = in(reg) rsp,
            rip = in(reg) rip,
            ss = const crate::gdt::UDATA as u64,
            cs = const crate::gdt::UCODE as u64,
            options(noreturn),
        );
    }
}
