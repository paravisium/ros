//! Fonctions attendues par la bibliothèque standard de Rust sur la plateforme
//! minimale « zkvm » (dont le moteur emprunte la configuration), et sources
//! d'aléa pour getrandom.

use core::num::NonZeroU32;

pub fn tsc() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { core::arch::asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack)) };
    ((hi as u64) << 32) | lo as u64
}

fn remplir(dest: *mut u8, n: usize) {
    let mut i = 0;
    while i < n {
        let v = ros_user::random_u64().to_le_bytes();
        let k = (n - i).min(8);
        unsafe { core::ptr::copy_nonoverlapping(v.as_ptr(), dest.add(i), k) };
        i += k;
    }
}

#[unsafe(no_mangle)]
unsafe extern "Rust" fn __getrandom_v03_custom(dest: *mut u8, len: usize) -> Result<(), getrandom03::Error> {
    remplir(dest, len);
    Ok(())
}

#[unsafe(no_mangle)]
unsafe extern "Rust" fn __getrandom_v04_custom(dest: *mut u8, len: usize) -> Result<(), getrandom04::Error> {
    remplir(dest, len);
    Ok(())
}

#[unsafe(no_mangle)]
extern "C" fn sys_alloc_aligned(nwords: usize, align: usize) -> *mut u8 {
    crate::allocateur::allouer(nwords * 4, align)
}

#[unsafe(no_mangle)]
extern "C" fn sys_alloc_words(nwords: usize) -> *mut u32 {
    crate::allocateur::allouer(nwords * 4, 8) as *mut u32
}

#[unsafe(no_mangle)]
extern "C" fn sys_rand(buf: *mut u32, words: usize) {
    remplir(buf as *mut u8, words * 4);
}

#[unsafe(no_mangle)]
extern "C" fn sys_panic(msg: *const u8, len: usize) -> ! {
    let s = unsafe { core::slice::from_raw_parts(msg, len) };
    crate::natifs::journal(&String::from_utf8_lossy(s));
    ros_user::exit(101)
}

#[unsafe(no_mangle)]
extern "C" fn sys_write(_fd: u32, buf: *const u8, n: usize) {
    let s = unsafe { core::slice::from_raw_parts(buf, n) };
    crate::natifs::journal(&String::from_utf8_lossy(s));
}

#[unsafe(no_mangle)]
extern "C" fn sys_log(buf: *const u8, n: usize) {
    sys_write(2, buf, n);
}

#[unsafe(no_mangle)]
extern "C" fn sys_getenv(_r: *mut u32, _w: usize, _n: *const u8, _l: usize) -> usize {
    usize::MAX
}

#[unsafe(no_mangle)]
extern "C" fn sys_argc() -> usize {
    0
}

#[unsafe(no_mangle)]
extern "C" fn sys_argv(_o: *mut u32, _n: usize, _i: usize) -> usize {
    0
}

#[unsafe(no_mangle)]
extern "C" fn sys_halt() {
    ros_user::exit(0)
}

#[unsafe(no_mangle)]
extern "C" fn sys_cycle_count() -> usize {
    tsc() as usize
}

#[unsafe(no_mangle)]
extern "C" fn sys_read(_fd: u32, _b: *mut u8, _n: usize) -> usize {
    0
}

#[allow(dead_code)]
fn _nz(_: NonZeroU32) {}
