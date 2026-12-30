//! Accès bas niveau x86_64 : ports d'E/S, MSR, TSC, registres de contrôle.

use core::arch::asm;

#[inline(always)]
pub unsafe fn outb(port: u16, v: u8) {
    unsafe { asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags)) }
}

#[inline(always)]
pub unsafe fn inb(port: u16) -> u8 {
    let v: u8;
    unsafe { asm!("in al, dx", out("al") v, in("dx") port, options(nomem, nostack, preserves_flags)) }
    v
}

#[inline(always)]
pub unsafe fn inw(port: u16) -> u16 {
    let v: u16;
    unsafe { asm!("in ax, dx", out("ax") v, in("dx") port, options(nomem, nostack, preserves_flags)) }
    v
}

#[inline(always)]
pub unsafe fn outw(port: u16, v: u16) {
    unsafe { asm!("out dx, ax", in("dx") port, in("ax") v, options(nomem, nostack, preserves_flags)) }
}

#[inline(always)]
pub unsafe fn inl(port: u16) -> u32 {
    let v: u32;
    unsafe { asm!("in eax, dx", out("eax") v, in("dx") port, options(nomem, nostack, preserves_flags)) }
    v
}

#[inline(always)]
pub unsafe fn outl(port: u16, v: u32) {
    unsafe { asm!("out dx, eax", in("dx") port, in("eax") v, options(nomem, nostack, preserves_flags)) }
}

#[inline(always)]
pub unsafe fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags)) }
    ((hi as u64) << 32) | lo as u64
}

#[inline(always)]
pub unsafe fn wrmsr(msr: u32, v: u64) {
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") v as u32, in("edx") (v >> 32) as u32, options(nostack, preserves_flags))
    }
}

pub mod msr {
    pub const APIC_BASE: u32 = 0x1B;
    pub const TSC_DEADLINE: u32 = 0x6E0;
    pub const X2APIC_ID: u32 = 0x802;
    pub const X2APIC_EOI: u32 = 0x80B;
    pub const X2APIC_SVR: u32 = 0x80F;
    pub const X2APIC_LVT_TIMER: u32 = 0x832;
    pub const EFER: u32 = 0xC000_0080;
}

/// Lecture du TSC sérialisée (lfence avant) pour les mesures.
#[inline(always)]
pub fn rdtsc() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("lfence", "rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack)) }
    ((hi as u64) << 32) | lo as u64
}

macro_rules! cr {
    ($get:ident, $set:ident, $reg:literal) => {
        #[inline(always)]
        pub fn $get() -> u64 {
            let v: u64;
            unsafe { asm!(concat!("mov {}, ", $reg), out(reg) v, options(nomem, nostack, preserves_flags)) }
            v
        }
        #[inline(always)]
        #[allow(dead_code)]
        pub unsafe fn $set(v: u64) {
            unsafe { asm!(concat!("mov ", $reg, ", {}"), in(reg) v, options(nostack, preserves_flags)) }
        }
    };
}
cr!(cr0, set_cr0, "cr0");
cr!(cr2, set_cr2, "cr2");
cr!(cr3, set_cr3, "cr3");
cr!(cr4, set_cr4, "cr4");

/// XCR0 (composants d'état sauvegardés par XSAVE).
pub unsafe fn xsetbv0(v: u64) {
    unsafe { asm!(".byte 0x0f, 0x01, 0xd1", in("ecx") 0u32, in("eax") v as u32, in("edx") (v >> 32) as u32, options(nostack)) }
}

/// xsave64 [rdi] : sauvegarde de l'état FPU/SSE/AVX (zone alignée sur 64 octets).
pub unsafe fn xsave(area: *mut u8) {
    unsafe {
        asm!(".byte 0x48, 0x0f, 0xae, 0x27", in("rdi") area, in("eax") u32::MAX, in("edx") u32::MAX, options(nostack))
    }
}

/// xsaveopt64 [rdi] : n'écrit que les composants modifiés depuis le dernier xrstor.
pub unsafe fn xsaveopt(area: *mut u8) {
    unsafe {
        asm!(".byte 0x48, 0x0f, 0xae, 0x37", in("rdi") area, in("eax") u32::MAX, in("edx") u32::MAX, options(nostack))
    }
}

/// xrstor64 [rdi]
pub unsafe fn xrstor(area: *const u8) {
    unsafe {
        asm!(".byte 0x48, 0x0f, 0xae, 0x2f", in("rdi") area, in("eax") u32::MAX, in("edx") u32::MAX, options(nostack))
    }
}

/// Masque les interruptions et renvoie si elles étaient actives.
#[inline(always)]
pub fn irq_save() -> bool {
    let flags: u64;
    unsafe { asm!("pushfq", "pop {}", "cli", out(reg) flags, options(nomem, preserves_flags)) }
    flags & (1 << 9) != 0
}

#[inline(always)]
pub fn irq_restore(was_on: bool) {
    if was_on {
        unsafe { asm!("sti", options(nomem, nostack)) }
    }
}

/// Active les interruptions et attend la prochaine, de façon atomique (sti;hlt).
#[inline(always)]
pub fn wait_irq() {
    unsafe { asm!("sti", "hlt", "cli", options(nomem, nostack)) }
}

pub fn halt_forever() -> ! {
    loop {
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) }
    }
}
