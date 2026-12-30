//! IPC synchrone par rendez-vous (modèle « appel / réponse », proche de seL4).
//!
//! - `call(ep, m)` : envoie m et attend la réponse.
//! - `recv(ep)` : attend un appel ; l'appelant devient la cible de la réponse.
//! - `reply_recv(ep, r)` : répond puis attend l'appel suivant, en un seul appel
//!   système (chemin rapide d'un serveur).

use crate::cap::E_INVAL;
use crate::sched::{self, BLOCKED, MAX_TASKS, NONE, TASKS};
use crate::sync::SpinLock;
use core::sync::atomic::{AtomicU16, Ordering};

const MAX_EP: usize = 16;

struct Endpoint {
    server: u32,
    callers: [u16; MAX_TASKS],
    head: usize,
    len: usize,
}

static EPS: [SpinLock<Endpoint>; MAX_EP] =
    [const { SpinLock::new(Endpoint { server: NONE, callers: [0; MAX_TASKS], head: 0, len: 0 }) }; MAX_EP];
static NEXT: AtomicU16 = AtomicU16::new(0);

pub fn new_endpoint() -> u16 {
    let e = NEXT.fetch_add(1, Ordering::Relaxed);
    assert!((e as usize) < MAX_EP, "trop de points de rendez-vous");
    e
}

pub fn call(ep: u16, m: u64) -> u64 {
    let me = sched::current();
    let t = &TASKS[me];
    {
        let mut e = EPS[ep as usize].lock();
        t.msg.store(m, Ordering::Relaxed);
        t.state.store(BLOCKED, Ordering::Release);
        if e.server != NONE {
            let s = e.server as usize;
            e.server = NONE;
            TASKS[s].msg.store(m, Ordering::Relaxed);
            TASKS[s].reply_to.store(me as u32, Ordering::Release);
            sched::wake(s);
        } else {
            let i = (e.head + e.len) % MAX_TASKS;
            e.callers[i] = me as u16;
            e.len += 1;
        }
    }
    sched::schedule(); // jusqu'à la réponse
    t.msg.load(Ordering::Acquire)
}

pub fn recv(ep: u16) -> u64 {
    let me = sched::current();
    let t = &TASKS[me];
    {
        let mut e = EPS[ep as usize].lock();
        if e.len > 0 {
            let c = e.callers[e.head] as usize;
            e.head = (e.head + 1) % MAX_TASKS;
            e.len -= 1;
            t.reply_to.store(c as u32, Ordering::Release);
            return TASKS[c].msg.load(Ordering::Acquire);
        }
        t.state.store(BLOCKED, Ordering::Release);
        e.server = me as u32;
    }
    sched::schedule(); // jusqu'à un appel
    t.msg.load(Ordering::Acquire)
}

pub fn reply(r: u64) -> i64 {
    let t = &TASKS[sched::current()];
    let c = t.reply_to.swap(NONE, Ordering::AcqRel);
    if c == NONE {
        return E_INVAL;
    }
    TASKS[c as usize].msg.store(r, Ordering::Release);
    sched::wake(c as usize);
    0
}

pub fn reply_recv(ep: u16, r: u64) -> u64 {
    reply(r);
    recv(ep)
}
