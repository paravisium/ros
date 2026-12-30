//! Port série COM1 (16550). Présent dans QEMU ; absent sur la plupart des
//! mini-PC, d'où la détection via le registre « scratch ».

use crate::arch::{inb, outb};

const COM1: u16 = 0x3F8;

pub struct Serial {
    present: bool,
}

impl Serial {
    pub const fn new() -> Self {
        Self { present: false }
    }

    pub fn init(&mut self) {
        unsafe {
            // Détection : on écrit/relit le registre scratch.
            outb(COM1 + 7, 0xA5);
            if inb(COM1 + 7) != 0xA5 {
                return;
            }
            outb(COM1 + 1, 0x00); // pas d'interruptions
            outb(COM1 + 3, 0x80); // DLAB
            outb(COM1, 0x01); // 115200 bauds
            outb(COM1 + 1, 0x00);
            outb(COM1 + 3, 0x03); // 8N1
            outb(COM1 + 2, 0xC7); // FIFO
            outb(COM1 + 4, 0x03);
        }
        self.present = true;
    }

    pub fn write_byte(&mut self, b: u8) {
        if !self.present {
            return;
        }
        unsafe {
            let mut spins = 0u32;
            while inb(COM1 + 5) & 0x20 == 0 && spins < 100_000 {
                spins += 1;
            }
            outb(COM1, b);
        }
    }
}
