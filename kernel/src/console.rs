//! Sortie texte du noyau : série + framebuffer, protégée par un verrou (multi-cœurs).

use crate::fb::FbConsole;
use crate::serial::Serial;
use crate::sync::SpinLock;
use core::fmt;

const LOG_SIZE: usize = 64 * 1024;

pub struct Console {
    serial: Serial,
    fb: Option<FbConsole>,
    /// Copie de tout ce qui est affiché (anneau), pour le journal à distance.
    log: [u8; LOG_SIZE],
    log_len: usize,
    fb_off: bool,
}

// Le framebuffer est une zone mémoire partagée : l'accès est sérialisé par le verrou.
unsafe impl Send for Console {}

pub static CONSOLE: SpinLock<Console> = SpinLock::new(Console { serial: Serial::new(), fb: None, log: [0; LOG_SIZE], log_len: 0, fb_off: false });

pub fn init(fb: Option<FbConsole>) {
    let mut c = CONSOLE.lock();
    c.serial.init();
    c.fb = fb;
}

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            self.log[self.log_len % LOG_SIZE] = b;
            self.log_len += 1;
            if b == b'\n' {
                self.serial.write_byte(b'\r');
            }
            self.serial.write_byte(b);
        }
        let off = self.fb_off;
        if let Some(fb) = self.fb.as_mut().filter(|_| !off) {
            for c in s.chars() {
                fb.put(c);
            }
        }
        Ok(())
    }
}

/// Copie le journal à partir de l'octet `off` (les 64 derniers Kio sont conservés).
pub fn read_log(off: usize, out: &mut [u8]) -> usize {
    let c = CONSOLE.lock();
    let start = off.max(c.log_len.saturating_sub(LOG_SIZE));
    let n = c.log_len.saturating_sub(start).min(out.len());
    for (i, o) in out[..n].iter_mut().enumerate() {
        *o = c.log[(start + i) % LOG_SIZE];
    }
    n
}

/// Le bureau graphique prend l'écran : la console n'y dessine plus (série et
/// journal réseau continuent).
pub fn release_screen() {
    CONSOLE.lock().fb_off = true;
}

/// Le bureau s'est arrêté : la console reprend l'écran.
pub fn reclaim_screen() {
    let mut c = CONSOLE.lock();
    c.fb_off = false;
    if let Some(fb) = c.fb.as_mut() {
        fb.clear();
    }
}

/// Nombre total d'octets écrits dans le journal depuis le démarrage.
pub fn log_total() -> usize {
    CONSOLE.lock().log_len
}

pub fn _print(args: fmt::Arguments) {
    use fmt::Write;
    let _ = CONSOLE.lock().write_fmt(args);
    crate::net::stream(); // journal réseau en continu (si actif)
}

#[macro_export]
macro_rules! kprint {
    ($($a:tt)*) => { $crate::console::_print(format_args!($($a)*)) };
}

#[macro_export]
macro_rules! kprintln {
    () => { $crate::kprint!("\n") };
    ($($a:tt)*) => { $crate::console::_print(format_args!("{}\n", format_args!($($a)*))) };
}
