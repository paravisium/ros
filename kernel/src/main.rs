//! Rcore — noyau de R OS.
//! Phase 1 : démarrage, affichage, mémoire, exceptions.
//! Phase 2 : GDT/TSS/IST, allocateur physique, tables de pages, x2APIC + timer, multi-cœurs.
//! Phase 3 : tâches, ordonnanceur préemptif, espace utilisateur, capacités, IPC.
//! Phase 4 : services matériels (disque AHCI en lecture seule, USB xHCI + clavier, …).

#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

mod ahci;
mod apic;
mod arch;
mod cap;
mod console;
mod cpu;
mod fb;
mod fs;
mod gdt;
mod idt;
mod info;
mod input;
mod ipc;
mod kbd;
mod keymap;
mod limine;
mod net;
mod pci;
mod paging;
mod pmm;
mod reset;
mod rtl8168;
mod sched;
mod serial;
mod services;
mod shm;
mod smp;
mod sync;
mod syscall;
mod tcp;
mod user;
mod xhci;

use core::sync::atomic::{AtomicU64, Ordering};

/// Secondes avant redémarrage automatique (paramètre reboot=N), 0 = jamais.
static REBOOT_SECS: AtomicU64 = AtomicU64::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn kmain() -> ! {
    // ---- Phase 1 -------------------------------------------------------------
    let fbinfo = limine::FRAMEBUFFER.response().and_then(|r| r.first());
    let fbcon = fbinfo.and_then(fb::FbConsole::new);
    let has_fb = fbcon.is_some();
    console::init(fbcon);

    kprintln!("R OS v{} — noyau Rcore", env!("CARGO_PKG_VERSION"));
    kprintln!("==========================================");

    if !limine::BASE_REVISION.is_supported() {
        panic!("révision du protocole Limine non prise en charge");
    }
    if let Some(bi) = limine::BOOTLOADER_INFO.response() {
        kprintln!("chargeur     : {} {}", bi.name(), bi.version());
    }
    kprintln!("framebuffer  : {}", if has_fb { "oui" } else { "non" });
    let cmdline = limine::CMDLINE.response().map(|c| c.get()).unwrap_or("");
    // La clé secrète ne doit jamais apparaître à l'écran ni dans le journal.
    kprint!("cmdline      : \"");
    for (i, w) in cmdline.split_ascii_whitespace().enumerate() {
        let sep = if i > 0 { " " } else { "" };
        if w.starts_with("rkey=") {
            kprint!("{}rkey=<masquée>", sep);
        } else {
            kprint!("{}{}", sep, w);
        }
    }
    kprintln!("\"");
    net::set_secret_from(cmdline);
    REBOOT_SECS.store(cmdline_value(cmdline, "reboot").unwrap_or(0), Ordering::Relaxed);

    let cpu = cpu::CpuInfo::detect();
    kprintln!("processeur   : {}", cpu.brand());
    kprintln!("TSC          : {} MHz", cpu.tsc_mhz);
    kprint!("fonctions    :");
    for (name, ok) in cpu::features() {
        kprint!(" {}{}", if ok { "+" } else { "-" }, name);
    }
    kprintln!();
    if !cpu::has_required() || cpu.tsc_mhz == 0 {
        panic!("x2APIC, timer TSC-deadline, RDPID et TSC étalonné requis");
    }

    let hhdm = limine::HHDM.response().expect("pas de HHDM").offset;
    if let Some(f) = fbinfo {
        *syscall::FB_INFO.lock() =
            Some((f.address as u64 - hhdm, f.width as u32, f.height as u32, f.pitch as u32, f.bpp as u32));
    }
    let mm = limine::MEMMAP.response().expect("pas de carte mémoire");
    let usable: u64 = mm.entries().filter(|e| e.kind == 0).map(|e| e.length).sum();
    kprintln!("mémoire      : {} Mio utilisables, {} régions", usable >> 20, mm.entries().count());

    // ---- Phase 2 : cœur de démarrage ----------------------------------------
    idt::build();
    smp::init_bsp(); // GDT + TSS (IST) + IDT + GS + x2APIC
    apic::disable_pic();
    kprintln!("GDT/TSS/IDT  : chargées (double faute sur pile IST1)");

    unsafe { core::arch::asm!("int3") };
    assert_eq!(idt::BREAKPOINTS.load(Ordering::Relaxed), 1, "#BP non reçu");

    const N: u64 = 100_000;
    let t0 = arch::rdtsc();
    for _ in 0..N {
        unsafe { core::arch::asm!("int3") };
    }
    let trap = (arch::rdtsc() - t0) / N;
    kprintln!("trap int3    : {} cycles ({} ns) aller-retour", trap, trap * 1000 / cpu.tsc_mhz);

    // Mémoire physique.
    pmm::init(hhdm, mm);
    let (free, total) = pmm::stats();
    kprintln!("PMM          : {} pages libres / {} ({} Mio)", free, total, total * 4 / 1024);

    // Tables de pages.
    let tables = paging::init(mm);
    kprintln!("pagination   : CR3={:#x}, {} pages-tables, W^X + NX + SMEP/SMAP/UMIP", arch::cr3(), tables);

    // Test PMM : allouer, écrire, relire, libérer.
    const T: usize = 4096;
    let mut frames = [0u64; T];
    let t0 = arch::rdtsc();
    for f in frames.iter_mut() {
        *f = pmm::alloc().expect("PMM vide");
    }
    let t_alloc = (arch::rdtsc() - t0) / T as u64;
    for (i, &f) in frames.iter().enumerate() {
        unsafe { (pmm::phys_to_virt(f) as *mut u64).write_volatile(f ^ i as u64) };
    }
    for (i, &f) in frames.iter().enumerate() {
        let v = unsafe { (pmm::phys_to_virt(f) as *const u64).read_volatile() };
        assert_eq!(v, f ^ i as u64, "corruption mémoire à {f:#x}");
    }
    let t0 = arch::rdtsc();
    for &f in frames.iter() {
        pmm::free(f);
    }
    let t_free = (arch::rdtsc() - t0) / T as u64;
    assert_eq!(pmm::stats().0, free - tables, "fuite de pages");
    kprintln!("test PMM     : {} pages OK — alloc {} cycles, free {} cycles", T, t_alloc, t_free);

    // ---- Phase 2 : timer + multi-cœurs --------------------------------------
    let period = cpu.tsc_mhz * 1000; // 1 ms
    apic::PERIOD.store(period, Ordering::Relaxed);

    let n = smp::start_aps();
    kprintln!("SMP          : {} cœurs annoncés, démarrage…", n);
    // Le timer du BSP démarre après l'affichage : écrire sur l'écran masque les
    // interruptions et fausserait la mesure de latence.
    apic::start_timer();

    const TICKS: u64 = 200;
    let deadline = arch::rdtsc() + cpu.tsc_mhz * 1_000_000 * 5; // 5 s max
    loop {
        let done = smp::CPUS[..n]
            .iter()
            .all(|c| c.online.load(Ordering::Acquire) && c.ticks.load(Ordering::Relaxed) >= TICKS);
        if done {
            break;
        }
        if arch::rdtsc() > deadline {
            panic!("des cœurs ne répondent pas");
        }
        arch::wait_irq();
    }
    apic::stop_timer();

    kprintln!("timer 1 kHz  : latence d'interruption (échéance → gestionnaire)");
    for c in &smp::CPUS[..n] {
        let t = c.ticks.load(Ordering::Relaxed);
        let avg = c.lat_sum.load(Ordering::Relaxed) / t;
        let max = c.lat_max.load(Ordering::Relaxed);
        kprintln!(
            "  cœur {} (x2APIC {}) : {} ticks, moy {} ns, max {} ns",
            c.index.load(Ordering::Relaxed),
            c.lapic.load(Ordering::Relaxed),
            t,
            avg * 1000 / cpu.tsc_mhz,
            max * 1000 / cpu.tsc_mhz
        );
    }

    // ---- Réseau : journal à distance -----------------------------------------
    net::init(cmdline);

    kprintln!("RCORE: phase2 OK");

    // ---- Phase 3 -------------------------------------------------------------
    phase3(cpu.tsc_mhz, n);
    kprintln!("RCORE: phase3 OK");

    // ---- Phase 4 -------------------------------------------------------------
    kprintln!("--- Phase 4 : services matériels ---");
    if let Some(mut d) = ahci::init() {
        ahci::show_gpt(&mut d);
        ahci::bench(&mut d);
        *ahci::DISK.lock() = Some(d);
    }
    // Fenêtres d'écriture (pfs=LBA:secteurs,…) puis système de fichiers.
    if let Some(p) = cmdline.split_ascii_whitespace().find_map(|w| w.strip_prefix("pfs=")) {
        let mut total = 0;
        {
            let mut w = ahci::WRITE_WINDOWS.lock();
            for part in p.split(',') {
                let Some((a, b)) = part.split_once(':') else { continue };
                if let (Ok(lba), Ok(n)) = (a.parse::<u64>(), b.parse::<u64>()) {
                    if w.1 < 16 && n % 8 == 0 {
                        let k = w.1;
                        w.0[k] = (lba, n);
                        w.1 += 1;
                        total += n;
                    }
                }
            }
            kprintln!("disque       : {} fenêtre(s) d'écriture, {} Mio (tout le reste en lecture seule)", w.1, total >> 11);
        }
        fs::init(total);
    }
    let usb = xhci::init();
    kprintln!("RCORE: phase4 OK");
    net::send_log();

    // ---- Mode interactif : gestionnaire de services + terminal ----------------
    if cmdline.split_ascii_whitespace().any(|w| w == "shell" || w == "gui") {
        match usb {
            Some(u) => xhci::start_task(u, 0),
            None => kprintln!("terminal     : pas de contrôleur USB"),
        }
        net::start_task(1);
        if let Some(s) = cmdline_value(cmdline, "maxtime") {
            sched::spawn("garde", watchdog, s, 3);
            kprintln!("garde        : retour automatique dans {} s (maxtime)", s);
        }
        // Pas d'écran branché (le firmware ne fournit alors aucun framebuffer) :
        // écran virtuel en mémoire, pour le bureau à distance.
        let gui = cmdline.split_ascii_whitespace().any(|w| w == "gui");
        if gui && syscall::FB_INFO.lock().is_none() {
            let (w, h) = (1920u32, 1080u32);
            let pages = (w as u64 * h as u64 * 4).div_ceil(pmm::PAGE);
            match pmm::alloc_contig(pages) {
                Some(p) => {
                    unsafe { core::ptr::write_bytes(pmm::phys_to_virt(p), 0, (pages * pmm::PAGE) as usize) };
                    *syscall::FB_INFO.lock() = Some((p, w, h, w * 4, 32));
                    kprintln!("écran        : aucun écran branché → écran virtuel {}×{} (visible par le bureau à distance)", w, h);
                }
                None => kprintln!("écran        : aucun écran, et pas de mémoire pour un écran virtuel"),
            }
        }
        kprintln!("services     : démarrage du gestionnaire");
        services::start(0, cmdline.split_ascii_whitespace().any(|w| w == "gui"));
        loop {
            arch::wait_irq(); // le BSP devient la tâche idle du cœur 0
        }
    }

    #[cfg(feature = "qemu-exit")]
    unsafe {
        arch::outl(0xf4, 0x10); // QEMU quitte avec le code (0x10<<1)|1 = 33
    }

    // « reboot=N » : succès → redémarrage après N secondes (retour au système par défaut).
    // En cas d'échec, on n'arrive jamais ici : la machine reste arrêtée sur le message.
    let n = REBOOT_SECS.load(Ordering::Relaxed);
    if n > 0 {
        reset::reboot_after(cpu.tsc_mhz, n);
    }

    loop {
        arch::wait_irq();
    }
}

// ---- Phase 3 : tests -----------------------------------------------------------

const YIELDS: u64 = 100_000;
static SWITCH_CYCLES: AtomicU64 = AtomicU64::new(0);
static PREEMPT_SEEN: [core::sync::atomic::AtomicBool; 2] =
    [const { core::sync::atomic::AtomicBool::new(false) }; 2];

extern "C" fn bench_a(_: u64) -> ! {
    let t0 = arch::rdtsc();
    for _ in 0..YIELDS {
        sched::yield_now();
    }
    SWITCH_CYCLES.store((arch::rdtsc() - t0) / (2 * YIELDS), Ordering::Relaxed);
    sched::exit_current(0)
}

extern "C" fn bench_b(_: u64) -> ! {
    for _ in 0..YIELDS {
        sched::yield_now();
    }
    sched::exit_current(0)
}

/// Boucle sans jamais céder le processeur : ne termine que si l'autre tâche a pu
/// s'exécuter entre-temps, c'est-à-dire si le timer préempte vraiment.
extern "C" fn spinner(i: u64) -> ! {
    let i = i as usize;
    PREEMPT_SEEN[i].store(true, Ordering::Release);
    let t = cpu::now_us();
    while !PREEMPT_SEEN[1 - i].load(Ordering::Acquire) {
        if cpu::now_us() - t > 1_000_000 {
            sched::exit_current(1);
        }
    }
    sched::exit_current(0)
}

fn wait_dead(ids: &[usize], ms: u64) {
    let end = cpu::now_us() + ms * 1000;
    while !ids.iter().all(|&i| sched::is_dead(i)) {
        if cpu::now_us() > end {
            for &i in ids {
                kprintln!("  tâche « {} » état {}", sched::name(i), sched::TASKS[i].state.load(Ordering::Relaxed));
            }
            panic!("des tâches ne se terminent pas");
        }
        arch::wait_irq();
    }
}

fn exit_code(id: usize) -> i64 {
    sched::TASKS[id].exit_code.load(Ordering::Relaxed)
}

fn run_time(id: usize) -> u64 {
    let t = &sched::TASKS[id];
    t.exit_tsc.load(Ordering::Relaxed) - t.start_tsc.load(Ordering::Relaxed)
}

fn phase3(mhz: u64, ncpu: usize) {
    use cap::{Cap, Object, R_RECV, R_SEND, R_WRITE};
    let on = |k: usize| k % ncpu;
    let ns = |cycles: u64| cycles * 1000 / mhz;

    kprintln!("--- Phase 3 : tâches, espace utilisateur, capacités, IPC ---");
    sched::enable();
    apic::start_timer(); // le BSP reçoit de nouveau les ticks

    // 1. Commutation de contexte entre deux tâches noyau (même cœur).
    let a = sched::spawn("bench-a", bench_a, 0, on(1));
    let b = sched::spawn("bench-b", bench_b, 0, on(1));
    wait_dead(&[a, b], 5000);
    let sw = SWITCH_CYCLES.load(Ordering::Relaxed);
    kprintln!("commutation  : {} cycles ({} ns) par changement de tâche", sw, ns(sw));

    // 2. Préemption : deux tâches qui ne cèdent jamais la main, sur le même cœur.
    let p0 = sched::spawn("spin-0", spinner, 0, on(2));
    let p1 = sched::spawn("spin-1", spinner, 1, on(2));
    wait_dead(&[p0, p1], 3000);
    assert!(exit_code(p0) == 0 && exit_code(p1) == 0, "pas de préemption");
    kprintln!("préemption   : OK (deux boucles infinies se partagent un cœur)");

    // 3. Espace utilisateur + capacités : « bonjour » n'a que la poignée 0 (console).
    let h = user::spawn("bonjour", user::hello(), &[Cap::new(Object::Console, R_WRITE)], on(2), false);
    wait_dead(&[h], 2000);
    let code = exit_code(h);
    kprintln!("capacités    : poignée 5 refusée -> {} ({})", code, cap::error_name(code));
    assert_eq!(code, cap::E_NOCAP, "la poignée absente aurait dû être refusée");

    // 4. Isolation : « intrus » lit la mémoire du noyau.
    let e = user::spawn("intrus", user::evil(), &[], on(3), false);
    wait_dead(&[e], 2000);
    assert_eq!(exit_code(e), -100, "l'intrus aurait dû être tué");
    kprintln!("isolation    : OK (intrus tué, noyau intact)");

    // 5. Appel système vide.
    let z = user::spawn("nul", user::null(), &[], on(3), false);
    wait_dead(&[z], 5000);
    let sc = run_time(z) / user::NULL_CALLS;
    kprintln!("appel système: {} cycles ({} ns) aller-retour ring 3 -> noyau -> ring 3", sc, ns(sc));

    // 6. IPC client/serveur sur le même cœur.
    let ep = ipc::new_endpoint();
    let _srv = user::spawn("ipc-server", user::server(), &[Cap::new(Object::Endpoint(ep), R_RECV)], on(1), false);
    let cl = user::spawn("client", user::client(), &[Cap::new(Object::Endpoint(ep), R_SEND)], on(1), false);
    wait_dead(&[cl], 10_000);
    assert_eq!(exit_code(cl), 0, "réponses IPC incorrectes");
    let rt = run_time(cl) / user::IPC_ROUNDS;
    kprintln!(
        "IPC          : {} appels vérifiés, {} cycles ({} ns) par aller-retour (2 espaces d'adressage)",
        user::IPC_ROUNDS,
        rt,
        ns(rt)
    );

    // 7. IPC entre deux cœurs : le réveil passe par une IPI.
    let ep2 = ipc::new_endpoint();
    let _srv2 = user::spawn("ipc-server-2", user::server(), &[Cap::new(Object::Endpoint(ep2), R_RECV)], on(2), false);
    let cl2 = user::spawn("client-2", user::client(), &[Cap::new(Object::Endpoint(ep2), R_SEND)], on(3), false);
    wait_dead(&[cl2], 20_000);
    assert_eq!(exit_code(cl2), 0, "réponses IPC inter-cœurs incorrectes");
    let rt2 = run_time(cl2) / user::IPC_ROUNDS;
    kprintln!("IPC 2 cœurs  : {} cycles ({} ns) par aller-retour (réveil par IPI)", rt2, ns(rt2));

    // 8. FPU/SSE/AVX : trois programmes sur le même cœur, chacun vérifie ses registres.
    let f: [usize; 3] = core::array::from_fn(|_| user::spawn("fpu", user::fpu(), &[], on(1), true));
    wait_dead(&f, 10_000);
    assert!(f.iter().all(|&i| exit_code(i) == 0), "registres FPU/AVX corrompus entre tâches");
    kprintln!(
        "FPU/AVX      : OK (xmm/ymm préservés sur 6000 changements de tâche, XSAVE {} octets)",
        cpu::XSAVE_SIZE.load(Ordering::Relaxed)
    );

    // 8b. Une tâche sans droit FPU qui exécute une instruction SSE est tuée.
    let s = user::spawn("sans-fpu", user::fpu(), &[], on(1), false);
    wait_dead(&[s], 2000);
    assert_eq!(exit_code(s), -100, "une tâche sans droit FPU a pu utiliser SSE");
    kprintln!("droit FPU    : OK (tâche sans droit FPU tuée à sa première instruction SSE)");

    // 9. Libération : on récupère toutes les tâches terminées, puis 50 cycles
    //    création / fin / libération ne doivent pas consommer une seule page.
    for id in [a, b, p0, p1, h, e, z, cl, cl2, s].into_iter().chain(f) {
        sched::reap(id);
    }
    let before = pmm::stats().0;
    for _ in 0..50 {
        let t = user::spawn("sortie", user::exit0(), &[], on(3), true);
        wait_dead(&[t], 2000);
        sched::reap(t);
    }
    let after = pmm::stats().0;
    assert_eq!(before, after, "fuite mémoire : {} pages perdues", before as i64 - after as i64);
    kprintln!("libération   : OK (50 programmes créés et détruits, 0 page perdue)");
    kprintln!("NMI reçues   : {}", idt::NMIS.load(Ordering::Relaxed));
}

/// Garde-fou de développement : redémarre la machine après `secs` secondes.
extern "C" fn watchdog(secs: u64) -> ! {
    let end = cpu::now_us() + secs * 1_000_000;
    while cpu::now_us() < end {
        sched::sleep_ms(1000);
    }
    kprintln!("\n[garde] délai maxtime écoulé : redémarrage");
    net::send_log();
    reset::reboot(cpu::TSC_MHZ.load(Ordering::Relaxed))
}

/// Lit un paramètre « clé=nombre » dans la ligne de commande.
fn cmdline_value(cmdline: &str, key: &str) -> Option<u64> {
    cmdline.split_ascii_whitespace().find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        if k == key { v.parse().ok() } else { None }
    })
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    unsafe { console::CONSOLE.force_unlock() };
    kprintln!("\n!!! PANIQUE NOYAU : {}", info);
    die()
}

/// Fin sur erreur (panique ou exception fatale) : envoie le journal par le réseau
/// s'il est actif, puis redémarre si reboot=N (sinon reste arrêté sur le message).
pub fn die() -> ! {
    #[cfg(feature = "qemu-exit")]
    unsafe {
        arch::outl(0xf4, 0x11); // code 35 = échec
    }
    kprintln!("RCORE: ECHEC");
    net::panic_send_log();
    let n = REBOOT_SECS.load(Ordering::Relaxed);
    if n > 0 {
        reset::reboot_after(cpu::TSC_MHZ.load(Ordering::Relaxed), n.max(10));
    }
    arch::halt_forever()
}
