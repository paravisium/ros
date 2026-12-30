//! Bibliothèque des programmes utilisateur R OS : appels système.
//!
//! ABI : numéro dans rax ; arguments dans rdi, rsi, rdx, r8, r9 ; résultat dans
//! rax (négatif = erreur). Le noyau écrase rcx, r11 et remet à zéro rdi, rsi,
//! rdx, r8, r9, r10 au retour.
//!
//! Chaque programme reçoit ses poignées (capacités) du gestionnaire de services ;
//! elles sont numérotées dans l'ordre où elles ont été accordées.

#![no_std]

pub mod cmd;
pub mod crypto;
pub mod dessin;
pub mod fenetre;
pub mod police;
pub mod rfb;
pub mod ssh;

use core::arch::asm;

pub const SYS_EXIT: u64 = 0;
pub const SYS_YIELD: u64 = 1;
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
pub const SYS_FS_LIST: u64 = 19;
pub const SYS_FS_READ: u64 = 20;
pub const SYS_FS_WRITE: u64 = 21;
pub const SYS_FS_DELETE: u64 = 22;
pub const ERR_FICHIER_ABSENT: i64 = -12;

/// Sujets de SYS_INFO.
pub mod info {
    pub const MEM: u64 = 0;
    pub const CPU: u64 = 1;
    pub const TASKS: u64 = 2;
    pub const DISK: u64 = 3;
    pub const NET: u64 = 4;
    pub const UPTIME: u64 = 5;
    pub const SERVICES: u64 = 6;
    pub const HEURE: u64 = 7;
    pub const PROCESSUS: u64 = 8;
}

#[inline(always)]
pub fn syscall(nr: u64, a0: u64, a1: u64, a2: u64, a3: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") nr as i64 => r,
            inlateout("rdi") a0 => _,
            inlateout("rsi") a1 => _,
            inlateout("rdx") a2 => _,
            inlateout("r8") a3 => _,
            lateout("r9") _,
            lateout("r10") _,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
    r
}

pub fn exit(code: i64) -> ! {
    syscall(SYS_EXIT, code as u64, 0, 0, 0);
    loop {}
}

pub fn write(cap: u64, s: &[u8]) -> i64 {
    syscall(SYS_WRITE, cap, s.as_ptr() as u64, s.len() as u64, 0)
}

/// Attend une touche ; renvoie le caractère (Unicode).
pub fn read_key(cap: u64) -> Option<char> {
    let r = syscall(SYS_READ_KEY, cap, 0, 0, 0);
    if r < 0 { None } else { char::from_u32(r as u32) }
}

/// Demande au noyau un texte d'information ; renvoie la partie remplie de `buf`.
pub fn sys_info(cap: u64, what: u64, buf: &mut [u8]) -> Result<&[u8], i64> {
    let r = syscall(SYS_INFO, cap, what, buf.as_mut_ptr() as u64, buf.len() as u64);
    if r < 0 { Err(r) } else { Ok(&buf[..r as usize]) }
}

pub fn reboot(cap: u64) -> i64 {
    syscall(SYS_REBOOT, cap, 0, 0, 0)
}

/// Attend un datagramme sur le port de la poignée ; renvoie sa taille.
pub fn net_recv(cap: u64, buf: &mut [u8]) -> Result<usize, i64> {
    let r = syscall(SYS_NET_RECV, cap, buf.as_mut_ptr() as u64, buf.len() as u64, 0);
    if r < 0 { Err(r) } else { Ok(r as usize) }
}

/// Répond à l'expéditeur du dernier datagramme reçu sur ce port.
pub fn net_send(cap: u64, data: &[u8]) -> i64 {
    syscall(SYS_NET_SEND, cap, data.as_ptr() as u64, data.len() as u64, 0)
}

/// Lit la clé secrète confiée à ce programme.
pub fn secret(cap: u64, out: &mut [u8; 32]) -> i64 {
    syscall(SYS_SECRET, cap, out.as_mut_ptr() as u64, 32, 0)
}

/// Nombre aléatoire matériel (RDRAND), ou compteur de cycles à défaut.
pub fn random_u64() -> u64 {
    for _ in 0..10 {
        let (v, ok): (u64, u8);
        // rdrand rax (encodage brut : la cible n'active pas l'extension RDRAND)
        unsafe { asm!(".byte 0x48, 0x0f, 0xc7, 0xf0", "setc {ok}", out("rax") v, ok = out(reg_byte) ok, options(nomem, nostack)) };
        if ok == 1 {
            return v;
        }
    }
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack)) };
    ((hi as u64) << 32) | lo as u64
}

pub struct FbInfo {
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub bpp: u32,
}

/// Projette l'écran dans l'espace du programme (poignée « écran graphique »).
pub fn fb_map(cap: u64) -> Result<(*mut u8, FbInfo), i64> {
    let mut d = [0u32; 4];
    let r = syscall(SYS_FB_MAP, cap, d.as_mut_ptr() as u64, 0, 0);
    if r < 0 {
        return Err(r);
    }
    Ok((r as u64 as *mut u8, FbInfo { width: d[0], height: d[1], pitch: d[2], bpp: d[3] }))
}

/// Mémoire zéro de `bytes` octets (arrondi à la page), jamais libérée avant la fin du programme.
pub fn mem_alloc(bytes: usize) -> Option<*mut u8> {
    let r = syscall(SYS_MEM_ALLOC, bytes.div_ceil(4096) as u64, 0, 0, 0);
    if r < 0 { None } else { Some(r as u64 as *mut u8) }
}

pub const EV_KEY: u32 = 1;
pub const EV_MOUSE: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Event {
    pub kind: u32,
    pub a: u32,
    pub dx: i32,
    pub dy: i32,
}

/// Événements clavier/souris ; attend au plus `timeout_ms` (0 = sans limite).
pub fn input_read(cap: u64, out: &mut [Event], timeout_ms: u64) -> usize {
    let r = syscall(SYS_INPUT_READ, cap, out.as_mut_ptr() as u64, out.len() as u64, timeout_ms);
    if r < 0 { 0 } else { r as usize }
}

/// Liste des fichiers (texte).
pub fn fs_list(cap: u64, buf: &mut [u8]) -> Result<&[u8], i64> {
    let r = syscall(SYS_FS_LIST, cap, buf.as_mut_ptr() as u64, buf.len() as u64, 0);
    if r < 0 { Err(r) } else { Ok(&buf[..r as usize]) }
}

/// Lit un fichier ; renvoie la partie remplie de `buf`.
pub fn fs_read<'a>(cap: u64, nom: &str, buf: &'a mut [u8]) -> Result<&'a [u8], i64> {
    let r = syscall5(SYS_FS_READ, cap, nom.as_ptr() as u64, nom.len() as u64, buf.as_mut_ptr() as u64, buf.len() as u64);
    if r < 0 { Err(r) } else { Ok(&buf[..r as usize]) }
}

/// Crée ou remplace un fichier.
pub fn fs_write(cap: u64, nom: &str, data: &[u8]) -> i64 {
    syscall5(SYS_FS_WRITE, cap, nom.as_ptr() as u64, nom.len() as u64, data.as_ptr() as u64, data.len() as u64)
}

pub fn fs_delete(cap: u64, nom: &str) -> i64 {
    syscall(SYS_FS_DELETE, cap, nom.as_ptr() as u64, nom.len() as u64, 0)
}

/// Appel système à 5 arguments (le 5e dans r9).
#[inline(always)]
pub fn syscall5(nr: u64, a0: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> i64 {
    let r: i64;
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") nr as i64 => r,
            inlateout("rdi") a0 => _,
            inlateout("rsi") a1 => _,
            inlateout("rdx") a2 => _,
            inlateout("r8") a3 => _,
            inlateout("r9") a4 => _,
            lateout("r10") _,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
    r
}

pub fn sleep_ms(ms: u64) {
    syscall(SYS_SLEEP_MS, ms, 0, 0, 0);
}

pub fn error_name(e: i64) -> &'static str {
    match e {
        -1 => "appel inconnu",
        -2 => "poignée inexistante",
        -3 => "droits insuffisants",
        -4 => "adresse invalide",
        -5 => "argument invalide",
        ERR_FICHIER_ABSENT => "fichier introuvable",
        _ => "erreur",
    }
}

/// Écriture formatée vers une poignée console : `print!(cap, ...)`.
pub struct Out(pub u64);
impl core::fmt::Write for Out {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        write(self.0, s.as_bytes());
        Ok(())
    }
}

#[macro_export]
macro_rules! print {
    ($cap:expr, $($a:tt)*) => {{
        use core::fmt::Write;
        let _ = write!($crate::Out($cap), $($a)*);
    }};
}
