//! Protocole de démarrage Limine (révision de base 3), écrit à la main.
//!
//! Le noyau dépose des « requêtes » dans la section `.requests`. Le chargeur les
//! trouve dans l'ELF, remplit le pointeur `response`, puis saute dans `kmain`.

use core::cell::UnsafeCell;
use core::ptr;

const COMMON: [u64; 2] = [0xc7b1dd30df4c8b88, 0x0a82e883a194f07b];

#[repr(C)]
pub struct BaseRevision(UnsafeCell<[u64; 3]>);
unsafe impl Sync for BaseRevision {}

impl BaseRevision {
    pub const fn new(rev: u64) -> Self {
        Self(UnsafeCell::new([0xf9562b2d5c95a6c8, 0x6a7b384944536bdc, rev]))
    }
    /// Le chargeur met le 3e mot à 0 s'il prend en charge la révision demandée.
    pub fn is_supported(&self) -> bool {
        unsafe { ptr::read_volatile(&(*self.0.get())[2]) == 0 }
    }
}

#[repr(C)]
pub struct Marker<const N: usize>([u64; N]);

#[repr(C)]
pub struct Request<R> {
    id: [u64; 4],
    revision: u64,
    response: UnsafeCell<*const R>,
}
unsafe impl<R> Sync for Request<R> {}

impl<R> Request<R> {
    pub const fn new(a: u64, b: u64) -> Self {
        Self { id: [COMMON[0], COMMON[1], a, b], revision: 0, response: UnsafeCell::new(ptr::null()) }
    }
    pub fn response(&self) -> Option<&'static R> {
        let p = unsafe { ptr::read_volatile(self.response.get()) };
        if p.is_null() { None } else { Some(unsafe { &*p }) }
    }
}

// ---- Réponses ---------------------------------------------------------------

#[repr(C)]
pub struct BootloaderInfo {
    pub revision: u64,
    name: *const u8,
    version: *const u8,
}
impl BootloaderInfo {
    pub fn name(&self) -> &'static str { unsafe { cstr(self.name) } }
    pub fn version(&self) -> &'static str { unsafe { cstr(self.version) } }
}

#[repr(C)]
pub struct Hhdm {
    pub revision: u64,
    pub offset: u64,
}

#[repr(C)]
pub struct MemmapResponse {
    pub revision: u64,
    count: u64,
    entries: *const *const MemEntry,
}
impl MemmapResponse {
    pub fn entries(&self) -> impl Iterator<Item = &'static MemEntry> {
        let (n, e) = (self.count as usize, self.entries);
        (0..n).map(move |i| unsafe { &**e.add(i) })
    }
}

#[repr(C)]
pub struct MemEntry {
    pub base: u64,
    pub length: u64,
    pub kind: u64,
}

#[repr(C)]
pub struct FramebufferResponse {
    pub revision: u64,
    count: u64,
    fbs: *const *const Framebuffer,
}
impl FramebufferResponse {
    pub fn first(&self) -> Option<&'static Framebuffer> {
        if self.count == 0 { None } else { Some(unsafe { &**self.fbs }) }
    }
}

#[repr(C)]
pub struct Framebuffer {
    pub address: *mut u8,
    pub width: u64,
    pub height: u64,
    pub pitch: u64,
    pub bpp: u16,
    pub memory_model: u8,
    pub red_size: u8,
    pub red_shift: u8,
    pub green_size: u8,
    pub green_shift: u8,
    pub blue_size: u8,
    pub blue_shift: u8,
    _unused: [u8; 7],
    pub edid_size: u64,
    pub edid: *const u8,
}

#[repr(C)]
pub struct Cmdline {
    pub revision: u64,
    cmdline: *const u8,
}
impl Cmdline {
    pub fn get(&self) -> &'static str { unsafe { cstr(self.cmdline) } }
}

#[repr(C)]
pub struct ExecAddr {
    pub revision: u64,
    pub physical_base: u64,
    pub virtual_base: u64,
}

/// Requête MP : forme particulière (champ `flags` après `response`).
#[repr(C)]
pub struct MpRequest {
    id: [u64; 4],
    revision: u64,
    response: UnsafeCell<*const MpResponse>,
    flags: u64,
}
unsafe impl Sync for MpRequest {}

impl MpRequest {
    pub fn response(&self) -> Option<&'static MpResponse> {
        let p = unsafe { ptr::read_volatile(self.response.get()) };
        if p.is_null() { None } else { Some(unsafe { &*p }) }
    }
}

#[repr(C)]
pub struct MpResponse {
    pub revision: u64,
    pub flags: u32,
    pub bsp_lapic_id: u32,
    count: u64,
    cpus: *const *const MpInfo,
}
impl MpResponse {
    pub fn cpus(&self) -> impl Iterator<Item = &'static MpInfo> {
        let (n, c) = (self.count as usize, self.cpus);
        (0..n).map(move |i| unsafe { &**c.add(i) })
    }
}

#[repr(C)]
pub struct MpInfo {
    pub processor_id: u32,
    pub lapic_id: u32,
    _reserved: u64,
    pub goto_address: core::sync::atomic::AtomicU64,
    pub extra_argument: u64,
}

unsafe fn cstr(p: *const u8) -> &'static str {
    if p.is_null() {
        return "?";
    }
    let mut n = 0;
    while unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    core::str::from_utf8(unsafe { core::slice::from_raw_parts(p, n) }).unwrap_or("?")
}

// ---- Requêtes du noyau ------------------------------------------------------

#[used]
#[unsafe(link_section = ".requests_start_marker")]
static START: Marker<4> = Marker([0xf6b8f4b39de7d1ae, 0xfab91a6940fcb9cf, 0x785c6ed015d3e316, 0x181e920a7852b9d9]);

#[used]
#[unsafe(link_section = ".requests")]
pub static BASE_REVISION: BaseRevision = BaseRevision::new(3);

#[used]
#[unsafe(link_section = ".requests")]
pub static BOOTLOADER_INFO: Request<BootloaderInfo> = Request::new(0xf55038d8e2a1202f, 0x279426fcf5f59740);

#[used]
#[unsafe(link_section = ".requests")]
pub static HHDM: Request<Hhdm> = Request::new(0x48dcf1cb8ad2b852, 0x63984e959a98244b);

#[used]
#[unsafe(link_section = ".requests")]
pub static MEMMAP: Request<MemmapResponse> = Request::new(0x67cf3d9d378a806f, 0xe304acdfc50c3c62);

#[used]
#[unsafe(link_section = ".requests")]
pub static FRAMEBUFFER: Request<FramebufferResponse> = Request::new(0x9d5827dcd881dd75, 0xa3148604f6fab11b);

#[used]
#[unsafe(link_section = ".requests")]
pub static EXEC_ADDR: Request<ExecAddr> = Request::new(0x71ba76863cc55f63, 0xb2644a48c516a487);

#[used]
#[unsafe(link_section = ".requests")]
pub static CMDLINE: Request<Cmdline> = Request::new(0x4b161536e598651e, 0xb390ad4a2f1f303a);

#[used]
#[unsafe(link_section = ".requests")]
pub static MP: MpRequest = MpRequest {
    id: [COMMON[0], COMMON[1], 0x95a67b819a1b857e, 0xa0b61b723b6a73e0],
    revision: 0,
    response: UnsafeCell::new(ptr::null()),
    flags: 1, // demander le mode x2APIC
};

#[used]
#[unsafe(link_section = ".requests_end_marker")]
static END: Marker<2> = Marker([0xadc0e0531bb10d03, 0x9572709f31764c62]);
