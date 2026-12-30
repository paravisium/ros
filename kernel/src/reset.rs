//! Redémarrage matériel de la machine.
//!
//! Ordre d'essai : registre de reset du chipset Intel (0xCF9), contrôleur
//! clavier 8042, puis triple faute (toujours efficace).

use crate::arch::{self, inb, outb};

fn delay_ms(tsc_mhz: u64, ms: u64) {
    let end = arch::rdtsc() + tsc_mhz * 1000 * ms;
    while arch::rdtsc() < end {
        core::hint::spin_loop();
    }
}

pub fn reboot(tsc_mhz: u64) -> ! {
    unsafe {
        core::arch::asm!("cli", options(nomem, nostack));
        // 1. Chipset : reset matériel (bit 1 = reset système, bit 2 = déclenchement).
        outb(0xCF9, 0x02);
        delay_ms(tsc_mhz, 1);
        outb(0xCF9, 0x06);
        delay_ms(tsc_mhz, 100);
        // 2. Contrôleur 8042 : impulsion sur la ligne RESET du CPU.
        for _ in 0..100_000 {
            if inb(0x64) & 0x02 == 0 {
                break;
            }
        }
        outb(0x64, 0xFE);
        delay_ms(tsc_mhz, 100);
        // 3. Triple faute : IDT vide puis exception.
        let null_idt = [0u16; 5];
        core::arch::asm!("lidt [{}]", "int3", in(reg) &null_idt, options(nostack));
    }
    arch::halt_forever()
}

/// Compte à rebours visible, puis redémarrage.
pub fn reboot_after(tsc_mhz: u64, seconds: u64) -> ! {
    crate::kprint!("redémarrage automatique dans");
    for s in (1..=seconds).rev() {
        crate::kprint!(" {}", s);
        delay_ms(tsc_mhz, 1000);
    }
    crate::kprintln!(" → reset");
    reboot(tsc_mhz)
}
