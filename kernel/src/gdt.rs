//! GDT et TSS par cœur. Le TSS fournit la pile IST1, utilisée par la double
//! faute : même si la pile noyau est corrompue, le gestionnaire s'exécute.

use crate::smp::MAX_CPUS;
use crate::sync::Global;
use core::arch::asm;

pub const KCODE: u16 = 0x08;
pub const KDATA: u16 = 0x10;
pub const UDATA: u16 = 0x18 | 3;
pub const UCODE: u16 = 0x20 | 3;
pub const TSS_SEL: u16 = 0x28;
pub const IST_DOUBLE_FAULT: u8 = 1;
pub const IST_NMI: u8 = 2;
pub const IST_MCE: u8 = 3;
const IST_COUNT: usize = 3;
const IST_SIZE: usize = 16 * 1024;

#[repr(C, packed(4))]
struct Tss {
    _r0: u32,
    rsp: [u64; 3],
    _r1: u64,
    ist: [u64; 7],
    _r2: u64,
    _r3: u16,
    iomap: u16,
}

#[repr(C, align(16))]
struct CpuTables {
    gdt: [u64; 7],
    tss: Tss,
}

#[repr(C, align(16))]
struct Stack([u8; IST_SIZE]);

const TABLES_INIT: CpuTables = CpuTables {
    gdt: [0; 7],
    tss: Tss { _r0: 0, rsp: [0; 3], _r1: 0, ist: [0; 7], _r2: 0, _r3: 0, iomap: 104 },
};

static TABLES: Global<[CpuTables; MAX_CPUS]> = Global::new([TABLES_INIT; MAX_CPUS]);
static IST_STACKS: Global<[[Stack; IST_COUNT]; MAX_CPUS]> =
    Global::new([const { [const { Stack([0; IST_SIZE]) }; IST_COUNT] }; MAX_CPUS]);

#[repr(C, packed)]
struct Gdtr {
    limit: u16,
    base: u64,
}

/// Charge la GDT et le TSS du cœur `cpu`. À appeler une fois par cœur.
pub fn init(cpu: usize) {
    // SAFETY : chaque cœur n'écrit que sa propre entrée.
    let t = unsafe { &mut TABLES.get()[cpu] };
    let stacks = unsafe { &IST_STACKS.get()[cpu] };
    for (i, s) in stacks.iter().enumerate() {
        t.tss.ist[i] = s.0.as_ptr() as u64 + IST_SIZE as u64;
    }

    let base = &t.tss as *const Tss as u64;
    let limit = (core::mem::size_of::<Tss>() - 1) as u64;
    t.gdt[0] = 0;
    t.gdt[1] = 0x00AF_9A00_0000_FFFF; // code noyau 64 bits
    t.gdt[2] = 0x00CF_9200_0000_FFFF; // données noyau
    t.gdt[3] = 0x00CF_F200_0000_FFFF; // données utilisateur (DPL 3)
    t.gdt[4] = 0x00AF_FA00_0000_FFFF; // code utilisateur 64 bits (DPL 3)
    t.gdt[5] = (limit & 0xFFFF)
        | ((base & 0xFF_FFFF) << 16)
        | (0x89 << 40) // TSS 64 bits disponible, présent
        | (((limit >> 16) & 0xF) << 48)
        | (((base >> 24) & 0xFF) << 56);
    t.gdt[6] = base >> 32;

    let gdtr = Gdtr { limit: (core::mem::size_of::<[u64; 7]>() - 1) as u16, base: t.gdt.as_ptr() as u64 };
    unsafe {
        asm!(
            "lgdt [{gdtr}]",
            "push {kcode}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            "mov ds, {kdata:x}",
            "mov es, {kdata:x}",
            "mov ss, {kdata:x}",
            "mov fs, {zero:x}",
            "mov gs, {zero:x}",
            "ltr {tss:x}",
            gdtr = in(reg) &gdtr,
            kcode = const KCODE as u64,
            kdata = in(reg) KDATA as u64,
            zero = in(reg) 0u64,
            tss = in(reg) TSS_SEL as u64,
            tmp = out(reg) _,
        );
    }
}

/// Pile noyau utilisée quand une interruption arrive en ring 3 (TSS.RSP0).
pub fn set_rsp0(cpu: usize, top: u64) {
    // SAFETY : seul le cœur `cpu` modifie son TSS.
    let t = unsafe { &mut TABLES.get()[cpu] };
    t.tss.rsp[0] = top;
}
