//! File d'événements d'entrée (clavier + souris) pour le programme qui détient
//! la poignée « entrées » (le bureau graphique).

use crate::sched::{self, BLOCKED, NONE, TASKS};
use crate::sync::SpinLock;
use core::sync::atomic::Ordering;

pub const KEY: u32 = 1;
pub const MOUSE: u32 = 2;

/// Événement transmis tel quel à l'espace utilisateur (16 octets).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Event {
    pub kind: u32,
    /// Touche : caractère Unicode ; souris : boutons (bit 0 gauche, 1 droit, 2 milieu).
    pub a: u32,
    /// Souris : déplacement horizontal / vertical.
    pub dx: i32,
    pub dy: i32,
}

impl Event {
    pub fn key(c: char) -> Self {
        Self { kind: KEY, a: c as u32, dx: 0, dy: 0 }
    }
    /// a = boutons (bits 0-7) | molette signée (bits 8-15).
    pub fn mouse(buttons: u8, dx: i8, dy: i8, molette: i8) -> Self {
        Self { kind: MOUSE, a: buttons as u32 | ((molette as u8 as u32) << 8), dx: dx as i32, dy: dy as i32 }
    }
}

const SIZE: usize = 256;

struct Queue {
    ev: [Event; SIZE],
    head: usize,
    len: usize,
    waiter: u32,
}

static Q: SpinLock<Queue> =
    SpinLock::new(Queue { ev: [Event { kind: 0, a: 0, dx: 0, dy: 0 }; SIZE], head: 0, len: 0, waiter: NONE });

pub fn push(e: Event) {
    let w = {
        let mut q = Q.lock();
        if q.len == SIZE {
            // file pleine : on écarte le plus ancien
            q.head = (q.head + 1) % SIZE;
            q.len -= 1;
        }
        let i = (q.head + q.len) % SIZE;
        q.ev[i] = e;
        q.len += 1;
        core::mem::replace(&mut q.waiter, NONE)
    };
    if w != NONE {
        sched::wake(w as usize);
    }
}

/// Copie les événements disponibles ; s'il n'y en a pas, attend au plus
/// `timeout_ms` (0 = sans limite). Renvoie 0 si le délai expire.
pub fn read(out: &mut [Event], timeout_ms: u64) -> usize {
    let me = sched::current();
    let deadline = if timeout_ms == 0 {
        0
    } else {
        crate::arch::rdtsc() + timeout_ms * 1000 * crate::cpu::TSC_MHZ.load(Ordering::Relaxed)
    };
    loop {
        if deadline != 0 && crate::arch::rdtsc() >= deadline {
            return 0;
        }
        {
            let mut q = Q.lock();
            if q.len > 0 {
                let n = q.len.min(out.len());
                for o in out[..n].iter_mut() {
                    *o = q.ev[q.head];
                    q.head = (q.head + 1) % SIZE;
                    q.len -= 1;
                }
                return n;
            }
            TASKS[me].state.store(BLOCKED, Ordering::Release);
            if deadline != 0 {
                TASKS[me].wake_at.store(deadline, Ordering::Release);
            }
            q.waiter = me as u32;
        }
        sched::schedule();
        TASKS[me].wake_at.store(0, Ordering::Relaxed);
    }
}
