//! Appels système (instruction `syscall`).
//!
//! ABI Rcore : numéro dans rax ; arguments dans rdi, rsi, rdx, r8, r9 ; résultat
//! dans rax (négatif = erreur). rcx, r11 et r10 sont écrasés.
//!
//! Le cœur courant est identifié par `rdpid` (registre TSC_AUX fixé par le noyau),
//! jamais par GS : le noyau ne fait aucune confiance à un registre modifiable par
//! l'espace utilisateur, et n'a pas besoin de `swapgs`.

use crate::cap::{self, Object, R_READ, R_RECV, R_SEND, R_WRITE};
use crate::smp::{CPUS, PerCpu};
use crate::{arch, ipc, kprint, paging, sched};
use core::mem::{offset_of, size_of};
use core::sync::atomic::Ordering;

pub const SYS_EXIT: u64 = 0;
pub const SYS_YIELD: u64 = 1;
pub const SYS_DEBUG_WRITE: u64 = 2;
pub const SYS_CALL: u64 = 3;
pub const SYS_RECV: u64 = 4;
pub const SYS_REPLY: u64 = 5;
pub const SYS_REPLY_RECV: u64 = 6;
pub const SYS_WRITE: u64 = 7;
pub const SYS_READ_KEY: u64 = 8;
pub const SYS_INFO: u64 = 9;
pub const SYS_REBOOT: u64 = 10;
pub const SYS_SLEEP_MS: u64 = 11;
pub const SYS_NET_RECV: u64 = 12;
pub const SYS_NET_SEND: u64 = 13;
pub const SYS_SECRET: u64 = 14;
pub const SYS_FB_MAP: u64 = 15;
pub const SYS_MEM_ALLOC: u64 = 16;
pub const SYS_INPUT_READ: u64 = 17;
pub const SYS_SHM_MAP: u64 = 18;
pub const SYS_FS_LIST: u64 = 19;
pub const SYS_FS_READ: u64 = 20;
pub const SYS_FS_WRITE: u64 = 21;
pub const SYS_FS_DELETE: u64 = 22;
pub const SYS_TCP_ACCEPT: u64 = 23;
pub const SYS_TCP_RECV: u64 = 24;
pub const SYS_TCP_SEND: u64 = 25;
pub const SYS_TCP_CLOSE: u64 = 26;
pub const SYS_DNS: u64 = 27;
pub const SYS_TCP_CONNECT: u64 = 28;
pub const SYS_TEMPS_UNIX: u64 = 29;
/// Injection d'un événement d'entrée (bureau à distance) : droit d'écriture sur « entrées ».
pub const SYS_INPUT_INJECT: u64 = 30;

/// Adresse où l'écran est projeté dans l'espace du bureau.
pub const FB_USER_BASE: u64 = 0x0000_2000_0000_0000;
/// Début du tas des programmes, et taille maximale (128 Mio).
const HEAP_BASE: u64 = 0x0000_1000_0000_0000;
const HEAP_MAX_PAGES: u64 = 32768;

/// Description de l'écran (renseignée au démarrage) : phys, largeur, hauteur, pas, bpp.
pub static FB_INFO: crate::sync::SpinLock<Option<(u64, u32, u32, u32, u32)>> = crate::sync::SpinLock::new(None);

const MSR_STAR: u32 = 0xC000_0081;
const MSR_LSTAR: u32 = 0xC000_0082;
const MSR_FMASK: u32 = 0xC000_0084;

unsafe extern "C" {
    fn syscall_entry();
}

core::arch::global_asm!(
    ".global syscall_entry",
    "syscall_entry:",
    // r10 ← &CPUS[cœur courant]
    "rdpid r10",
    "imul r10, r10, {size}",
    "lea r10, [r10 + {cpus}]",
    // Bascule sur la pile noyau de la tâche courante.
    "mov [r10 + {user_rsp}], rsp",
    "mov rsp, [r10 + {kstack}]",
    "push qword ptr [r10 + {user_rsp}]",
    "push rcx", // rip utilisateur
    "push r11", // rflags utilisateur
    "push rbp",
    "push rbx",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    // dispatch(nr, a0, a1, a2, a3, a4) selon l'ABI System V
    "mov rcx, rdx",
    "mov rdx, rsi",
    "mov rsi, rdi",
    "mov rdi, rax",
    "sti",
    "call {dispatch}",
    "cli",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbx",
    "pop rbp",
    "pop r11",
    "pop rcx",
    "pop rsp",
    // Ne rien laisser fuiter du noyau dans les registres jetables.
    "xor edi, edi",
    "xor esi, esi",
    "xor edx, edx",
    "xor r8d, r8d",
    "xor r9d, r9d",
    "xor r10d, r10d",
    "sysretq",
    size = const size_of::<PerCpu>(),
    cpus = sym CPUS,
    user_rsp = const offset_of!(PerCpu, user_rsp),
    kstack = const offset_of!(PerCpu, kstack_top),
    dispatch = sym syscall_dispatch,
);

/// Configure `syscall` sur le cœur courant.
pub fn init_cpu() {
    unsafe {
        arch::wrmsr(arch::msr::EFER, arch::rdmsr(arch::msr::EFER) | 1); // SCE
        // SYSRET dérive SS (+8) et CS (+16) de ce sélecteur. Avec un RPL nul
        // dans STAR, le SS observé sur AMD reste à 0x18 et IRET le refuse
        // lors de l'interruption suivante en espace utilisateur.
        let retour = u64::from(crate::gdt::UDATA - 8);
        arch::wrmsr(MSR_STAR, (retour << 48) | (u64::from(crate::gdt::KCODE) << 32));
        arch::wrmsr(MSR_LSTAR, syscall_entry as *const () as u64);
        // Masqués à l'entrée : IF, TF, DF, AC, NT, IOPL.
        arch::wrmsr(MSR_FMASK, 0x47700);
    }
}

extern "C" fn syscall_dispatch(nr: u64, a0: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> u64 {
    let r: i64 = match nr {
        SYS_EXIT => sched::exit_current(a0 as i64),
        SYS_YIELD => {
            sched::yield_now();
            0
        }
        SYS_DEBUG_WRITE => debug_write(a0, a1, a2, true),
        SYS_WRITE => debug_write(a0, a1, a2, false),
        SYS_READ_KEY => match need(a0, R_READ, Object::Keyboard) {
            Ok(()) => crate::kbd::read() as i64,
            Err(e) => e,
        },
        SYS_INFO => sys_info(a0, a1, a2, a3),
        SYS_REBOOT => match need(a0, R_WRITE, Object::Power) {
            Ok(()) => {
                kprint!("\n[noyau] redémarrage demandé par « {} »\n", sched::name(sched::current()));
                crate::net::send_log();
                #[cfg(feature = "qemu-exit")]
                unsafe {
                    arch::outl(0xf4, 0x10);
                }
                crate::reset::reboot(crate::cpu::TSC_MHZ.load(Ordering::Relaxed))
            }
            Err(e) => e,
        },
        SYS_NET_RECV => net_recv(a0, a1, a2),
        SYS_NET_SEND => net_send(a0, a1, a2),
        SYS_SECRET => match need(a0, R_READ, Object::Secret) {
            Ok(()) => match *crate::net::SECRET.lock() {
                Some(k) if a2 >= 32 => {
                    let cr3 = sched::TASKS[sched::current()].cr3.load(Ordering::Relaxed);
                    if paging::copy_to_user(cr3, a1, &k) { 32 } else { cap::E_FAULT }
                }
                _ => cap::E_INVAL,
            },
            Err(e) => e,
        },
        SYS_FB_MAP => fb_map(a0, a1),
        SYS_MEM_ALLOC => mem_alloc(a0),
        SYS_INPUT_READ => input_read(a0, a1, a2, a3),
        SYS_SHM_MAP => shm_map(a0, a1),
        SYS_FS_LIST => fs_list(a0, a1, a2),
        SYS_FS_READ => fs_read(a0, a1, a2, a3, a4),
        SYS_FS_WRITE => fs_write(a0, a1, a2, a3, a4),
        SYS_FS_DELETE => fs_delete(a0, a1, a2),
        // a1 = génération de la connexion (renvoyée par ACCEPT)
        SYS_TCP_ACCEPT => match tcp_port(a0) {
            Ok(_) => crate::tcp::accepter(a1) as i64,
            Err(e) => e,
        },
        SYS_TCP_RECV => tcp_recv(a0, a1, a2, a3),
        SYS_INPUT_INJECT => match need(a0, R_WRITE, Object::Input) {
            Ok(()) if (1..=3).contains(&a1) => {
                crate::input::push(crate::input::Event { kind: a1 as u32, a: a2 as u32, dx: a3 as u32 as i32, dy: (a3 >> 32) as u32 as i32 });
                0
            }
            Ok(()) => cap::E_INVAL,
            Err(e) => e,
        },
        // Heure UTC (pas de poignée : l'heure n'est pas un secret, et TLS en a besoin
        // pour vérifier la validité des certificats).
        SYS_TEMPS_UNIX => crate::info::temps_unix(),
        SYS_DNS => match need(a0, R_READ, Object::NetClient) {
            Ok(()) => {
                let mut nb = [0u8; 256];
                let n = (a2 as usize).min(253);
                let cr3 = sched::TASKS[sched::current()].cr3.load(Ordering::Relaxed);
                if !paging::copy_from_user(cr3, a1, &mut nb[..n]) {
                    cap::E_FAULT
                } else {
                    let nom = core::str::from_utf8(&nb[..n]).unwrap_or("");
                    match crate::net::resoudre_nom(nom) {
                        Some(ip) => {
                            kprint!("[dns] {} → {}.{}.{}.{}\n", nom, ip[0], ip[1], ip[2], ip[3]);
                            u32::from_be_bytes(ip) as i64
                        }
                        None => {
                            kprint!("[dns] {} : échec\n", nom);
                            cap::E_INVAL
                        }
                    }
                }
            }
            Err(e) => e,
        },
        SYS_TCP_CONNECT => match need(a0, R_WRITE, Object::NetClient) {
            Ok(()) => {
                let ip = (a1 as u32).to_be_bytes();
                let r = crate::tcp::connecter(ip, a2 as u16);
                kprint!("[tcp] « {} » → {}.{}.{}.{}:{} : {}\n", sched::name(sched::current()), ip[0], ip[1], ip[2], ip[3], a2, if r.is_some() { "connecté" } else { "échec" });
                match r {
                    Some(n) => n as i64,
                    None => cap::E_INVAL,
                }
            }
            Err(e) => e,
        },
        SYS_TCP_SEND => tcp_send(a0, a1, a2, a3),
        SYS_TCP_CLOSE => match tcp_port(a0) {
            Ok(_) => {
                crate::tcp::fermer(a1);
                0
            }
            Err(e) => e,
        },
        SYS_SLEEP_MS => {
            sched::sleep_ms(a0.min(60_000));
            0
        }
        SYS_CALL => match endpoint(a0, R_SEND) {
            Ok(ep) => ipc::call(ep, a1) as i64,
            Err(e) => e,
        },
        SYS_RECV => match endpoint(a0, R_RECV) {
            Ok(ep) => ipc::recv(ep) as i64,
            Err(e) => e,
        },
        SYS_REPLY => ipc::reply(a0),
        SYS_REPLY_RECV => match endpoint(a0, R_RECV) {
            Ok(ep) => ipc::reply_recv(ep, a1) as i64,
            Err(e) => e,
        },
        _ => cap::E_NOSYS,
    };
    r as u64
}

fn endpoint(h: u64, need: u8) -> Result<u16, i64> {
    let t = &sched::TASKS[sched::current()];
    match t.caps.lock().check(h, need)? {
        Object::Endpoint(e) => Ok(e),
        _ => Err(cap::E_INVAL),
    }
}

/// Vérifie que la poignée `h` désigne bien `obj` avec les droits `rights`.
fn need(h: u64, rights: u8, obj: Object) -> Result<(), i64> {
    let t = &sched::TASKS[sched::current()];
    if t.caps.lock().check(h, rights)? == obj { Ok(()) } else { Err(cap::E_INVAL) }
}

/// Projette l'écran dans l'espace du programme ; écrit (largeur, hauteur, pas,
/// bpp) à `info` et renvoie l'adresse de la projection.
fn fb_map(h: u64, info: u64) -> i64 {
    if let Err(e) = need(h, R_WRITE, Object::Framebuffer) {
        return e;
    }
    let Some((phys, w, hgt, pitch, bpp)) = *FB_INFO.lock() else { return cap::E_INVAL };
    let t = &sched::TASKS[sched::current()];
    let cr3 = t.cr3.load(Ordering::Relaxed);
    let mut d = [0u8; 16];
    for (i, v) in [w, hgt, pitch, bpp].iter().enumerate() {
        d[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
    }
    if !paging::copy_to_user(cr3, info, &d) {
        return cap::E_FAULT;
    }
    if t.fb_pages.load(Ordering::Relaxed) == 0 {
        let pages = (pitch as u64 * hgt as u64).div_ceil(crate::pmm::PAGE);
        paging::map_user_wc(cr3, FB_USER_BASE, phys, pages);
        t.fb_pages.store(pages, Ordering::Relaxed);
        crate::console::release_screen();
        kprint!("[noyau] écran confié à « {} » ({}×{})\n", sched::name(sched::current()), w, hgt);
    }
    FB_USER_BASE as i64
}

/// Alloue `pages` pages de mémoire zéro pour le programme (tas), renvoie l'adresse.
/// Pages de tas allouées par une tâche.
pub fn pages_tas(id: usize) -> u64 {
    let n = sched::TASKS[id].heap_next.load(Ordering::Relaxed);
    if n == 0 { 0 } else { (n - HEAP_BASE) / crate::pmm::PAGE }
}

fn mem_alloc(pages: u64) -> i64 {
    let t = &sched::TASKS[sched::current()];
    let cr3 = t.cr3.load(Ordering::Relaxed);
    let mut next = t.heap_next.load(Ordering::Relaxed);
    if next == 0 {
        next = HEAP_BASE;
    }
    if pages == 0 || (next - HEAP_BASE) / crate::pmm::PAGE + pages > HEAP_MAX_PAGES {
        return cap::E_INVAL;
    }
    for i in 0..pages {
        let Some(p) = crate::pmm::alloc_zeroed() else { return cap::E_INVAL };
        paging::map_user(cr3, next + i * crate::pmm::PAGE, p, true, false);
    }
    t.heap_next.store(next + pages * crate::pmm::PAGE, Ordering::Relaxed);
    next as i64
}

/// Poignée TCP : port en écoute ou client réseau (la connexion elle-même est
/// en plus vérifiée par le noyau : elle doit appartenir à la tâche).
/// Délai de réception écoulé sans données.
const E_DELAI: i64 = -11;

fn tcp_port(h: u64) -> Result<u16, i64> {
    let t = &sched::TASKS[sched::current()];
    match t.caps.lock().check(h, R_READ | R_WRITE)? {
        Object::TcpPort(p) => Ok(p),
        Object::NetClient => Ok(0),
        _ => Err(cap::E_INVAL),
    }
}

fn tcp_recv(h: u64, numero: u64, ptr: u64, len: u64) -> i64 {
    if let Err(e) = tcp_port(h) {
        return e;
    }
    // bits 32-63 de `len` : délai maximal en ms (0 = attente sans limite)
    let delai = len >> 32;
    let len = len & 0xFFFF_FFFF;
    let mut buf = [0u8; 4096];
    let Some(n) = crate::tcp::recevoir(numero, &mut buf[..(len as usize).min(4096)], delai) else { return E_DELAI };
    let cr3 = sched::TASKS[sched::current()].cr3.load(Ordering::Relaxed);
    if paging::copy_to_user(cr3, ptr, &buf[..n]) { n as i64 } else { cap::E_FAULT }
}

fn tcp_send(h: u64, numero: u64, ptr: u64, len: u64) -> i64 {
    if let Err(e) = tcp_port(h) {
        return e;
    }
    let cr3 = sched::TASKS[sched::current()].cr3.load(Ordering::Relaxed);
    let mut buf = [0u8; 4096];
    let mut fait = 0u64;
    while fait < len {
        let n = (len - fait).min(4096) as usize;
        if !paging::copy_from_user(cr3, ptr + fait, &mut buf[..n]) {
            return cap::E_FAULT;
        }
        if !crate::tcp::envoyer(numero, &buf[..n]) {
            return cap::E_INVAL;
        }
        fait += n as u64;
    }
    len as i64
}

/// Nom de fichier lu dans la mémoire du programme.
fn nom_fichier(ptr: u64, len: u64, out: &mut [u8; 64]) -> Result<usize, i64> {
    if len == 0 || len > crate::fs::NOM_MAX as u64 {
        return Err(cap::E_INVAL);
    }
    let cr3 = sched::TASKS[sched::current()].cr3.load(Ordering::Relaxed);
    if !paging::copy_from_user(cr3, ptr, &mut out[..len as usize]) {
        return Err(cap::E_FAULT);
    }
    core::str::from_utf8(&out[..len as usize]).map_err(|_| cap::E_INVAL)?;
    Ok(len as usize)
}

/// Erreur du système de fichiers : message noyau → code + trace.
fn fs_err(e: &str) -> i64 {
    kprint!("[fichiers] {}\n", e);
    match e {
        "fichier introuvable" => cap::E_NOCAP - 10,
        _ => cap::E_INVAL,
    }
}

fn fs_list(h: u64, ptr: u64, len: u64) -> i64 {
    if let Err(e) = need(h, R_READ, Object::Files) {
        return e;
    }
    let mut data = [0u8; 3000];
    let mut b = crate::info::Buf { data: &mut data, len: 0 };
    if !crate::fs::lister(&mut b) {
        return cap::E_INVAL;
    }
    let n = b.len.min(len as usize);
    let cr3 = sched::TASKS[sched::current()].cr3.load(Ordering::Relaxed);
    if paging::copy_to_user(cr3, ptr, &data[..n]) { n as i64 } else { cap::E_FAULT }
}

fn fs_read(h: u64, nptr: u64, nlen: u64, buf: u64, len: u64) -> i64 {
    if let Err(e) = need(h, R_READ, Object::Files) {
        return e;
    }
    let mut nb = [0u8; 64];
    let n = match nom_fichier(nptr, nlen, &mut nb) {
        Ok(n) => n,
        Err(e) => return e,
    };
    let nom = core::str::from_utf8(&nb[..n]).unwrap_or("");
    let cr3 = sched::TASKS[sched::current()].cr3.load(Ordering::Relaxed);
    match crate::fs::lire(nom, |data| {
        let k = data.len().min(len as usize);
        if paging::copy_to_user(cr3, buf, &data[..k]) { k as i64 } else { cap::E_FAULT }
    }) {
        Ok(r) => r,
        Err(e) => fs_err(e),
    }
}

fn fs_write(h: u64, nptr: u64, nlen: u64, data: u64, len: u64) -> i64 {
    if let Err(e) = need(h, R_WRITE, Object::Files) {
        return e;
    }
    let mut nb = [0u8; 64];
    let n = match nom_fichier(nptr, nlen, &mut nb) {
        Ok(n) => n,
        Err(e) => return e,
    };
    let nom = core::str::from_utf8(&nb[..n]).unwrap_or("");
    let cr3 = sched::TASKS[sched::current()].cr3.load(Ordering::Relaxed);
    match crate::fs::ecrire(nom, len, |dst| paging::copy_from_user(cr3, data, dst)) {
        Ok(()) => len as i64,
        Err(e) => fs_err(e),
    }
}

fn fs_delete(h: u64, nptr: u64, nlen: u64) -> i64 {
    if let Err(e) = need(h, R_WRITE, Object::Files) {
        return e;
    }
    let mut nb = [0u8; 64];
    let n = match nom_fichier(nptr, nlen, &mut nb) {
        Ok(n) => n,
        Err(e) => return e,
    };
    match crate::fs::supprimer(core::str::from_utf8(&nb[..n]).unwrap_or("")) {
        Ok(()) => 0,
        Err(e) => fs_err(e),
    }
}

/// Projette la zone partagée de la poignée `h` ; écrit sa taille à `size_ptr`.
fn shm_map(h: u64, size_ptr: u64) -> i64 {
    let t = &sched::TASKS[sched::current()];
    let (obj, rights) = {
        let caps = t.caps.lock();
        match caps.check(h, R_READ) {
            Ok(o) => (o, caps.check(h, R_READ | R_WRITE).is_ok()),
            Err(e) => return e,
        }
    };
    let Object::SharedMem(id) = obj else { return cap::E_INVAL };
    let cr3 = t.cr3.load(Ordering::Relaxed);
    let Some((addr, size)) = crate::shm::map(id as usize, cr3, rights) else { return cap::E_INVAL };
    t.shm_mask.fetch_or(1 << id, Ordering::Relaxed);
    if !paging::copy_to_user(cr3, size_ptr, &size.to_le_bytes()) {
        return cap::E_FAULT;
    }
    addr as i64
}

fn input_read(h: u64, ptr: u64, max: u64, timeout_ms: u64) -> i64 {
    if let Err(e) = need(h, R_READ, Object::Input) {
        return e;
    }
    let mut ev = [crate::input::Event { kind: 0, a: 0, dx: 0, dy: 0 }; 64];
    let n = crate::input::read(&mut ev[..(max as usize).clamp(1, 64)], timeout_ms);
    let bytes = unsafe { core::slice::from_raw_parts(ev.as_ptr() as *const u8, n * 16) };
    let cr3 = sched::TASKS[sched::current()].cr3.load(Ordering::Relaxed);
    if paging::copy_to_user(cr3, ptr, bytes) { n as i64 } else { cap::E_FAULT }
}

/// Poignée de port UDP avec les droits `rights`.
fn net_port(h: u64, rights: u8) -> Result<u16, i64> {
    let t = &sched::TASKS[sched::current()];
    match t.caps.lock().check(h, rights)? {
        Object::NetPort(p) => Ok(p),
        _ => Err(cap::E_INVAL),
    }
}

fn net_recv(h: u64, ptr: u64, len: u64) -> i64 {
    if let Err(e) = net_port(h, R_READ) {
        return e;
    }
    let mut buf = [0u8; 1472];
    let n = crate::net::recv_blocking(&mut buf[..(len as usize).min(1472)]);
    let cr3 = sched::TASKS[sched::current()].cr3.load(Ordering::Relaxed);
    if paging::copy_to_user(cr3, ptr, &buf[..n]) { n as i64 } else { cap::E_FAULT }
}

fn net_send(h: u64, ptr: u64, len: u64) -> i64 {
    if let Err(e) = net_port(h, R_WRITE) {
        return e;
    }
    if len > 1400 {
        return cap::E_INVAL;
    }
    let mut buf = [0u8; 1400];
    let cr3 = sched::TASKS[sched::current()].cr3.load(Ordering::Relaxed);
    if !paging::copy_from_user(cr3, ptr, &mut buf[..len as usize]) {
        return cap::E_FAULT;
    }
    if crate::net::reply(&buf[..len as usize]) { len as i64 } else { cap::E_INVAL }
}

fn sys_info(h: u64, what: u64, ptr: u64, len: u64) -> i64 {
    if let Err(e) = need(h, R_READ, Object::SysInfo) {
        return e;
    }
    let mut data = [0u8; 3000];
    let mut b = crate::info::Buf { data: &mut data, len: 0 };
    if !crate::info::render(what, &mut b) {
        return cap::E_INVAL;
    }
    let n = b.len.min(len as usize);
    let cr3 = sched::TASKS[sched::current()].cr3.load(Ordering::Relaxed);
    if !paging::copy_to_user(cr3, ptr, &data[..n]) {
        return cap::E_FAULT;
    }
    n as i64
}

fn debug_write(h: u64, ptr: u64, len: u64, prefix: bool) -> i64 {
    let id = sched::current();
    let t = &sched::TASKS[id];
    match t.caps.lock().check(h, R_WRITE) {
        Ok(Object::Console) => {}
        Ok(_) => return cap::E_INVAL,
        Err(e) => return e,
    }
    if len > 4096 {
        return cap::E_INVAL;
    }
    let cr3 = t.cr3.load(Ordering::Relaxed);
    let mut buf = [0u8; 512];
    let mut done = 0u64;
    if prefix {
        kprint!("[{}] ", sched::name(id));
    }
    while done < len {
        let n = (len - done).min(buf.len() as u64) as usize;
        if !paging::copy_from_user(cr3, ptr + done, &mut buf[..n]) {
            return cap::E_FAULT;
        }
        match core::str::from_utf8(&buf[..n]) {
            Ok(s) => kprint!("{}", s),
            Err(_) => kprint!("<{} octets non UTF-8>", n),
        }
        done += n as u64;
    }
    len as i64
}
