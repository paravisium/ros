//! RFS : système de fichiers simple de R OS.
//!
//! Il vit dans un « disque logique » fait de fenêtres physiques (paramètre pfs=),
//! mises bout à bout. Blocs de 4 Kio :
//!   bloc 0      : superbloc (signature « PARAFS01 », taille)
//!   blocs 1-2   : répertoire (128 entrées de 64 octets)
//!   bloc 3      : table d'occupation (1 bit par bloc)
//!   blocs 4..   : données (chaque fichier = blocs contigus)
//! Ordre des écritures : données, table d'occupation, répertoire, puis vidage du
//! cache du disque ; une coupure au mauvais moment perd au pire le dernier fichier.

use crate::ahci::{DISK, WRITE_WINDOWS};
use crate::sync::SpinLock;
use crate::{kprintln, pmm};
use core::fmt::Write;

const MAGIC: &[u8; 8] = b"PARAFS01";
const BLOC: u64 = 4096;
const SECT_PAR_BLOC: u64 = 8;
const DIR_START: u64 = 1;
const DIR_BLOCS: u64 = 2;
const BITMAP_BLOC: u64 = 3;
const DATA_START: u64 = 4;
const ENTREES: usize = (DIR_BLOCS * BLOC / 64) as usize;
pub const NOM_MAX: usize = 40;
pub const FICHIER_MAX: u64 = 1 << 20; // 1 Mio
const TAMPON_PAGES: u64 = FICHIER_MAX / 4096;

struct Fs {
    total: u64, // blocs
    dir: [u8; (DIR_BLOCS * BLOC) as usize],
    bitmap: [u8; BLOC as usize],
    tampon: u64, // 1 Mio contigu (physique)
}

static FS: SpinLock<Option<Fs>> = SpinLock::new(None);

/// Secteur physique d'un secteur logique (fenêtres mises bout à bout).
fn physique(logique: u64) -> Option<u64> {
    let (w, n) = *WRITE_WINDOWS.lock();
    let mut base = 0;
    for &(s, c) in &w[..n] {
        if logique < base + c {
            return Some(s + logique - base);
        }
        base += c;
    }
    None
}

fn lire_bloc(b: u64, phys_buf: u64) -> Result<(), &'static str> {
    let p = physique(b * SECT_PAR_BLOC).ok_or("bloc hors du disque")?;
    // Un bloc ne chevauche jamais deux fenêtres : toutes ont une taille multiple de 8 secteurs.
    DISK.lock().as_mut().ok_or("pas de disque")?.read(p, SECT_PAR_BLOC, phys_buf)
}

fn ecrire_bloc(b: u64, phys_buf: u64) -> Result<(), &'static str> {
    let p = physique(b * SECT_PAR_BLOC).ok_or("bloc hors du disque")?;
    DISK.lock().as_mut().ok_or("pas de disque")?.write(p, SECT_PAR_BLOC, phys_buf)
}

fn flush() -> Result<(), &'static str> {
    DISK.lock().as_mut().ok_or("pas de disque")?.flush()
}

impl Fs {
    fn buf(&self) -> *mut u8 {
        pmm::phys_to_virt(self.tampon)
    }

    fn charger(&mut self, b: u64, dst: &mut [u8]) -> Result<(), &'static str> {
        for (k, morceau) in dst.chunks_mut(BLOC as usize).enumerate() {
            lire_bloc(b + k as u64, self.tampon)?;
            unsafe { core::ptr::copy_nonoverlapping(self.buf(), morceau.as_mut_ptr(), morceau.len()) };
        }
        Ok(())
    }

    fn sauver(&self, b: u64, src: &[u8]) -> Result<(), &'static str> {
        for (k, morceau) in src.chunks(BLOC as usize).enumerate() {
            unsafe {
                core::ptr::write_bytes(self.buf(), 0, BLOC as usize);
                core::ptr::copy_nonoverlapping(morceau.as_ptr(), self.buf(), morceau.len());
            }
            ecrire_bloc(b + k as u64, self.tampon)?;
        }
        Ok(())
    }

    fn entree(&self, i: usize) -> &[u8] {
        &self.dir[i * 64..i * 64 + 64]
    }

    fn nom(&self, i: usize) -> &str {
        let e = self.entree(i);
        let n = (e[1] as usize).min(NOM_MAX);
        core::str::from_utf8(&e[2..2 + n]).unwrap_or("?")
    }

    fn champ(&self, i: usize, off: usize) -> u64 {
        let e = self.entree(i);
        u32::from_le_bytes(e[off..off + 4].try_into().unwrap()) as u64
    }

    fn chercher(&self, nom: &str) -> Option<usize> {
        (0..ENTREES).find(|&i| self.entree(i)[0] == 1 && self.nom(i) == nom)
    }

    fn occupe(&self, b: u64) -> bool {
        self.bitmap[(b / 8) as usize] & (1 << (b % 8)) != 0
    }

    fn marquer(&mut self, debut: u64, n: u64, v: bool) {
        for b in debut..debut + n {
            let (o, m) = ((b / 8) as usize, 1u8 << (b % 8));
            if v {
                self.bitmap[o] |= m;
            } else {
                self.bitmap[o] &= !m;
            }
        }
    }

    fn libres(&self) -> u64 {
        (DATA_START..self.total).filter(|&b| !self.occupe(b)).count() as u64
    }

    /// Premier emplacement de `n` blocs contigus libres.
    fn allouer(&self, n: u64) -> Option<u64> {
        let mut debut = DATA_START;
        let mut long = 0;
        for b in DATA_START..self.total {
            if self.occupe(b) {
                long = 0;
                debut = b + 1;
            } else {
                long += 1;
                if long == n {
                    return Some(debut);
                }
            }
        }
        None
    }

    fn formater(&mut self, total: u64) -> Result<(), &'static str> {
        self.total = total.min(BLOC * 8);
        self.dir.fill(0);
        self.bitmap.fill(0);
        self.marquer(0, DATA_START, true);
        let mut sb = [0u8; 64];
        sb[..8].copy_from_slice(MAGIC);
        sb[8..16].copy_from_slice(&self.total.to_le_bytes());
        self.sauver(0, &sb)?;
        let dir = self.dir;
        self.sauver(DIR_START, &dir)?;
        let bm = self.bitmap;
        self.sauver(BITMAP_BLOC, &bm)?;
        flush()
    }

    fn sauver_meta(&self) -> Result<(), &'static str> {
        self.sauver(BITMAP_BLOC, &self.bitmap)?;
        self.sauver(DIR_START, &self.dir)?;
        flush()
    }
}

/// Monte RFS (ou le formate s'il est vierge). `secteurs` : taille du disque logique.
pub fn init(secteurs: u64) {
    if DISK.lock().is_none() || secteurs < DATA_START * SECT_PAR_BLOC * 2 {
        return;
    }
    let Some(tampon) = pmm::alloc_contig(TAMPON_PAGES) else { return };
    let mut fs = Fs { total: secteurs / SECT_PAR_BLOC, dir: [0; (DIR_BLOCS * BLOC) as usize], bitmap: [0; BLOC as usize], tampon };
    let mut sb = [0u8; 64];
    if let Err(e) = fs.charger(0, &mut sb) {
        kprintln!("RFS       : lecture impossible ({})", e);
        return;
    }
    if &sb[..8] != MAGIC {
        let t = fs.total;
        match fs.formater(t) {
            Ok(()) => kprintln!("RFS       : disque vierge, formaté ({} Mio)", t * BLOC >> 20),
            Err(e) => {
                kprintln!("RFS       : formatage impossible ({})", e);
                return;
            }
        }
    } else {
        fs.total = u64::from_le_bytes(sb[8..16].try_into().unwrap()).min(secteurs / SECT_PAR_BLOC);
        let mut dir = [0u8; (DIR_BLOCS * BLOC) as usize];
        let mut bm = [0u8; BLOC as usize];
        if fs.charger(DIR_START, &mut dir).is_err() || fs.charger(BITMAP_BLOC, &mut bm).is_err() {
            kprintln!("RFS       : métadonnées illisibles");
            return;
        }
        fs.dir = dir;
        fs.bitmap = bm;
    }
    let n = (0..ENTREES).filter(|&i| fs.entree(i)[0] == 1).count();
    kprintln!(
        "RFS       : monté — {} fichier(s), {} Kio libres sur {} Kio",
        n,
        fs.libres() * 4,
        (fs.total - DATA_START) * 4
    );
    *FS.lock() = Some(fs);
}

pub fn nom_valide(nom: &str) -> bool {
    !nom.is_empty() && nom.len() <= NOM_MAX && !nom.contains(['/', ' ']) && !nom.chars().any(|c| c.is_control())
}

/// Liste lisible des fichiers.
pub fn lister(out: &mut crate::info::Buf) -> bool {
    let g = FS.lock();
    let Some(fs) = g.as_ref() else { return false };
    let mut n = 0;
    for i in (0..ENTREES).filter(|&i| fs.entree(i)[0] == 1) {
        let _ = writeln!(out, "  {:<40} {:>8} octets", fs.nom(i), fs.champ(i, 44));
        n += 1;
    }
    if n == 0 {
        let _ = writeln!(out, "  (aucun fichier)");
    }
    let _ = writeln!(out, "{} fichier(s) — {} Kio libres sur {} Kio", n, fs.libres() * 4, (fs.total - DATA_START) * 4);
    true
}

/// Lit un fichier dans le tampon noyau ; appelle `f` avec son contenu.
pub fn lire<R>(nom: &str, f: impl FnOnce(&[u8]) -> R) -> Result<R, &'static str> {
    let g = FS.lock();
    let fs = g.as_ref().ok_or("pas de système de fichiers")?;
    let i = fs.chercher(nom).ok_or("fichier introuvable")?;
    let (taille, debut, blocs) = (fs.champ(i, 44), fs.champ(i, 48), fs.champ(i, 52));
    for k in 0..blocs {
        lire_bloc(debut + k, fs.tampon + k * BLOC)?;
    }
    let contenu = unsafe { core::slice::from_raw_parts(fs.buf(), taille as usize) };
    Ok(f(contenu))
}

/// Écrit (crée ou remplace) un fichier ; `remplir` copie les données dans le tampon.
pub fn ecrire(nom: &str, taille: u64, remplir: impl FnOnce(&mut [u8]) -> bool) -> Result<(), &'static str> {
    if !nom_valide(nom) {
        return Err("nom invalide (1 à 40 caractères, sans espace ni /)");
    }
    if taille > FICHIER_MAX {
        return Err("fichier trop grand (1 Mio maximum)");
    }
    let mut g = FS.lock();
    let fs = g.as_mut().ok_or("pas de système de fichiers")?;
    let ancien = fs.chercher(nom);
    // Libère l'ancien contenu (en mémoire seulement tant que tout n'est pas écrit).
    if let Some(i) = ancien {
        let (d, b) = (fs.champ(i, 48), fs.champ(i, 52));
        fs.marquer(d, b, false);
    }
    let blocs = taille.div_ceil(BLOC).max(1);
    let Some(debut) = fs.allouer(blocs) else {
        if let Some(i) = ancien {
            let (d, b) = (fs.champ(i, 48), fs.champ(i, 52));
            fs.marquer(d, b, true);
        }
        return Err("plus de place");
    };
    let i = match ancien.or_else(|| (0..ENTREES).find(|&i| fs.entree(i)[0] == 0)) {
        Some(i) => i,
        None => return Err("répertoire plein (128 fichiers)"),
    };
    // 1. données
    let tampon = unsafe { core::slice::from_raw_parts_mut(fs.buf(), (blocs * BLOC) as usize) };
    tampon.fill(0);
    if !remplir(&mut tampon[..taille as usize]) {
        return Err("adresse invalide");
    }
    for k in 0..blocs {
        ecrire_bloc(debut + k, fs.tampon + k * BLOC)?;
    }
    // 2. table d'occupation et répertoire
    fs.marquer(debut, blocs, true);
    let e = &mut fs.dir[i * 64..i * 64 + 64];
    e.fill(0);
    e[0] = 1;
    e[1] = nom.len() as u8;
    e[2..2 + nom.len()].copy_from_slice(nom.as_bytes());
    e[44..48].copy_from_slice(&(taille as u32).to_le_bytes());
    e[48..52].copy_from_slice(&(debut as u32).to_le_bytes());
    e[52..56].copy_from_slice(&(blocs as u32).to_le_bytes());
    fs.sauver_meta()
}

pub fn supprimer(nom: &str) -> Result<(), &'static str> {
    let mut g = FS.lock();
    let fs = g.as_mut().ok_or("pas de système de fichiers")?;
    let i = fs.chercher(nom).ok_or("fichier introuvable")?;
    let (d, b) = (fs.champ(i, 48), fs.champ(i, 52));
    fs.marquer(d, b, false);
    fs.dir[i * 64..i * 64 + 64].fill(0);
    fs.sauver_meta()
}
