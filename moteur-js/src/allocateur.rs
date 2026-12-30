//! Allocateur du moteur JS : classes de tailles (16 o à 4 Kio, listes de
//! blocs libres) pour les innombrables petits objets de Boa, et tas à liste
//! chaînée pour les gros blocs. Un seul fil d'exécution : pas de verrou.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;

const PETIT: usize = 24 << 20;
const GROS: usize = 24 << 20;
const CLASSES: usize = 9; // 16 … 4096

struct Etat {
    bump: usize,
    fin: usize,
    libres: [usize; CLASSES],
    gros: linked_list_allocator::Heap,
}

pub struct Tas(UnsafeCell<Etat>);
unsafe impl Sync for Tas {}

#[global_allocator]
static TAS: Tas = Tas(UnsafeCell::new(Etat { bump: 0, fin: 0, libres: [0; CLASSES], gros: linked_list_allocator::Heap::empty() }));

pub fn initialiser() {
    let (Some(p), Some(g)) = (ros_user::mem_alloc(PETIT), ros_user::mem_alloc(GROS)) else { ros_user::exit(3) };
    let e = unsafe { &mut *TAS.0.get() };
    e.bump = p as usize;
    e.fin = p as usize + PETIT;
    unsafe { e.gros.init(g, GROS) };
}

fn classe(taille: usize) -> Option<usize> {
    if taille > 4096 {
        return None;
    }
    let t = taille.max(16).next_power_of_two();
    Some(t.trailing_zeros() as usize - 4)
}

unsafe impl GlobalAlloc for Tas {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let e = unsafe { &mut *self.0.get() };
        if let Some(k) = classe(l.size().max(l.align())) {
            let t = 16usize << k;
            let tete = e.libres[k];
            if tete != 0 {
                e.libres[k] = unsafe { *(tete as *const usize) };
                return tete as *mut u8;
            }
            let p = (e.bump + t - 1) & !(t - 1);
            if p + t <= e.fin {
                e.bump = p + t;
                return p as *mut u8;
            }
        }
        e.gros.allocate_first_fit(l).map(|p| p.as_ptr()).unwrap_or(core::ptr::null_mut())
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        let e = unsafe { &mut *self.0.get() };
        let a = p as usize;
        let debut_petit = e.fin - PETIT;
        if a >= debut_petit && a < e.fin {
            if let Some(k) = classe(l.size().max(l.align())) {
                unsafe { *(a as *mut usize) = e.libres[k] };
                e.libres[k] = a;
            }
            return;
        }
        unsafe { e.gros.deallocate(core::ptr::NonNull::new_unchecked(p), l) };
    }
}

/// Pour les appels de la plateforme (`sys_alloc_aligned`).
pub fn allouer(taille: usize, align: usize) -> *mut u8 {
    unsafe { TAS.alloc(Layout::from_size_align(taille.max(1), align.max(1).next_power_of_two()).unwrap()) }
}
