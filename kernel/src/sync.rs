//! Synchronisation.
//!
//! - `SpinLock<T>` : verrou à tickets (équitable, FIFO), masque les interruptions
//!   pendant la section critique pour éviter l'interblocage avec un gestionnaire.
//! - `Global<T>` : conteneur statique sans verrou, pour les tables écrites une fois
//!   par cœur pendant son initialisation (GDT, TSS, IDT).

use crate::arch;
use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU32, Ordering};

pub struct Global<T>(UnsafeCell<T>);
unsafe impl<T> Sync for Global<T> {}

impl<T> Global<T> {
    pub const fn new(v: T) -> Self {
        Self(UnsafeCell::new(v))
    }
    /// # Safety
    /// Pas d'accès concurrent à la même donnée.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn get(&self) -> &mut T {
        unsafe { &mut *self.0.get() }
    }
}

pub struct SpinLock<T> {
    next: AtomicU32,
    serving: AtomicU32,
    data: UnsafeCell<T>,
}
unsafe impl<T: Send> Sync for SpinLock<T> {}

pub struct Guard<'a, T> {
    lock: &'a SpinLock<T>,
    irq: bool,
}

impl<T> SpinLock<T> {
    pub const fn new(v: T) -> Self {
        Self { next: AtomicU32::new(0), serving: AtomicU32::new(0), data: UnsafeCell::new(v) }
    }

    pub fn lock(&self) -> Guard<'_, T> {
        let irq = arch::irq_save();
        let ticket = self.next.fetch_add(1, Ordering::Relaxed);
        while self.serving.load(Ordering::Acquire) != ticket {
            core::hint::spin_loop();
        }
        Guard { lock: self, irq }
    }

    /// Prend le verrou seulement s'il est libre (sinon None, sans attendre).
    pub fn try_lock(&self) -> Option<Guard<'_, T>> {
        let irq = arch::irq_save();
        let t = self.serving.load(Ordering::Acquire);
        if self.next.compare_exchange(t, t.wrapping_add(1), Ordering::Acquire, Ordering::Relaxed).is_ok() {
            Some(Guard { lock: self, irq })
        } else {
            arch::irq_restore(irq);
            None
        }
    }

    /// Libère de force (chemin de panique uniquement).
    pub unsafe fn force_unlock(&self) {
        self.serving.store(self.next.load(Ordering::Relaxed), Ordering::Release);
    }
}

impl<T> Deref for Guard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.lock.data.get() }
    }
}
impl<T> DerefMut for Guard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.data.get() }
    }
}
impl<T> Drop for Guard<'_, T> {
    fn drop(&mut self) {
        self.lock.serving.fetch_add(1, Ordering::Release);
        arch::irq_restore(self.irq);
    }
}
