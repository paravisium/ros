//! Tampon clavier du noyau : la tâche USB y dépose les caractères, un programme
//! détenteur d'une poignée « clavier » les lit (lecture bloquante).

use crate::sched::{self, BLOCKED, NONE, TASKS};
use crate::sync::SpinLock;
use core::sync::atomic::Ordering;

const SIZE: usize = 256;

struct Buf {
    data: [char; SIZE],
    head: usize,
    len: usize,
    waiter: u32,
}

static KBD: SpinLock<Buf> = SpinLock::new(Buf { data: ['\0'; SIZE], head: 0, len: 0, waiter: NONE });

/// Dépose un caractère (perdu si le tampon est plein) et réveille le lecteur.
pub fn push(c: char) {
    let w = {
        let mut b = KBD.lock();
        if b.len < SIZE {
            let i = (b.head + b.len) % SIZE;
            b.data[i] = c;
            b.len += 1;
        }
        core::mem::replace(&mut b.waiter, NONE)
    };
    if w != NONE {
        sched::wake(w as usize);
    }
}

/// Lecture bloquante d'un caractère.
pub fn read() -> char {
    let me = sched::current();
    loop {
        {
            let mut b = KBD.lock();
            if b.len > 0 {
                let c = b.data[b.head];
                b.head = (b.head + 1) % SIZE;
                b.len -= 1;
                return c;
            }
            TASKS[me].state.store(BLOCKED, Ordering::Release);
            b.waiter = me as u32;
        }
        sched::schedule();
    }
}
