//! Serveur VNC (protocole RFB 3.3 / 3.7 / 3.8), transporté dans un canal SSH
//! chiffré (« ssh -L 5900:localhost:5900 ») : aucune authentification VNC
//! propre, la connexion SSH par clé ed25519 en tient lieu.
//!
//! Image : zone partagée remplie par le bureau (en-tête « RVNC », largeur,
//! hauteur, compteur d'images ; pixels à +4096). Seuls les blocs de 64×64
//! modifiés depuis le dernier envoi sont transmis (encodage Hextile si le
//! client le connaît : tuiles unies compactées, sinon brut).
//! Entrées : clavier (keysyms X11) et souris absolue, injectés au bureau.

/// Injection d'un événement (type, a, x/dx, y/dy).
pub trait Injecteur {
    fn injecter(&mut self, kind: u32, a: u32, x: i32, y: i32);
}

#[derive(Clone, Copy, PartialEq)]
struct Format {
    bpp: u8,
    gros_boutiste: bool,
    rmax: u16,
    gmax: u16,
    bmax: u16,
    rs: u8,
    gs: u8,
    bs: u8,
}

const NATIF: Format = Format { bpp: 32, gros_boutiste: false, rmax: 255, gmax: 255, bmax: 255, rs: 16, gs: 8, bs: 0 };
const BLOC: i32 = 64;

pub struct Rfb {
    etat: u8, // 0 version, 1 choix sécurité, 2 ClientInit, 3 messages
    v33: bool,
    v38: bool,
    entree: [u8; 1024],
    en: usize,
    a_ignorer: usize,
    fmt: Format,
    hextile: bool,
    demande: bool,
    complet: bool,
    compteur_vu: u32,
    boutons: u8,
    // image de l'écran
    ecran: *const u32,
    w: i32,
    h: i32,
    compteur: *const u32,
    // copie de la dernière image envoyée
    prec: *mut u32,
    // file de sortie
    file: *mut u8,
    file_cap: usize,
    deb: usize,
    fin: usize,
}

impl Rfb {
    /// `zone` : base de la zone « écran » ; `prec` : w×h pixels ; `file` : tampon de sortie.
    pub unsafe fn nouveau(zone: *const u8, prec: *mut u32, file: *mut u8, file_cap: usize) -> Option<Self> {
        let e = zone as *const u32;
        unsafe {
            if e.read_volatile() != 0x434E_5652 {
                return None;
            }
            let (w, h) = (e.add(1).read_volatile() as i32, e.add(2).read_volatile() as i32);
            let mut r = Rfb {
                etat: 0,
                v33: false,
                v38: true,
                entree: [0; 1024],
                en: 0,
                a_ignorer: 0,
                fmt: NATIF,
                hextile: false,
                demande: false,
                complet: true,
                compteur_vu: 0,
                boutons: 0,
                ecran: zone.add(4096) as *const u32,
                w,
                h,
                compteur: e.add(3),
                prec,
                file,
                file_cap,
                deb: 0,
                fin: 0,
            };
            r.ecrire(b"RFB 003.008\n");
            Some(r)
        }
    }

    pub fn largeur(&self) -> i32 {
        self.w
    }
    pub fn hauteur(&self) -> i32 {
        self.h
    }

    fn ecrire(&mut self, d: &[u8]) {
        if self.fin + d.len() > self.file_cap {
            return;
        }
        unsafe { core::ptr::copy_nonoverlapping(d.as_ptr(), self.file.add(self.fin), d.len()) };
        self.fin += d.len();
    }

    fn u8(&mut self, v: u8) {
        self.ecrire(&[v]);
    }
    fn u16(&mut self, v: u16) {
        self.ecrire(&v.to_be_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.ecrire(&v.to_be_bytes());
    }

    /// Données reçues du client.
    pub fn recevoir(&mut self, mut d: &[u8], inj: &mut dyn Injecteur) {
        while !d.is_empty() {
            if self.a_ignorer > 0 {
                let k = self.a_ignorer.min(d.len());
                self.a_ignorer -= k;
                d = &d[k..];
                continue;
            }
            let k = (self.entree.len() - self.en).min(d.len());
            self.entree[self.en..self.en + k].copy_from_slice(&d[..k]);
            self.en += k;
            d = &d[k..];
            loop {
                let pris = self.message(inj);
                if pris == 0 {
                    break;
                }
                self.entree.copy_within(pris..self.en, 0);
                self.en -= pris;
            }
            if self.en == self.entree.len() {
                self.en = 0; // message inconnu ou trop long : on repart de zéro
            }
        }
    }

    /// Traite un message complet en tête de `entree` ; renvoie sa taille (0 = incomplet).
    fn message(&mut self, inj: &mut dyn Injecteur) -> usize {
        let b = self.entree;
        let n = self.en;
        match self.etat {
            0 => {
                if n < 12 {
                    return 0;
                }
                let mineure = (b[8] - b'0') as u32 * 100 + (b[9] - b'0') as u32 * 10 + (b[10].wrapping_sub(b'0')) as u32;
                self.v33 = mineure < 7;
                self.v38 = mineure >= 8;
                if self.v33 {
                    self.u32(1); // aucune authentification (le tunnel SSH en tient lieu)
                    self.etat = 2;
                } else {
                    self.ecrire(&[1, 1]);
                    self.etat = 1;
                }
                12
            }
            1 => {
                if n < 1 {
                    return 0;
                }
                if self.v38 {
                    self.u32(0);
                }
                self.etat = 2;
                1
            }
            2 => {
                if n < 1 {
                    return 0;
                }
                // ServerInit
                self.u16(self.w as u16);
                self.u16(self.h as u16);
                self.ecrire(&[32, 24, 0, 1]);
                self.u16(255);
                self.u16(255);
                self.u16(255);
                self.ecrire(&[16, 8, 0, 0, 0, 0]);
                let nom = "R OS — bureau à distance".as_bytes();
                self.u32(nom.len() as u32);
                self.ecrire(nom);
                self.etat = 3;
                1
            }
            _ => {
                if n < 1 {
                    return 0;
                }
                match b[0] {
                    0 => {
                        if n < 20 {
                            return 0;
                        }
                        let f = &b[4..20];
                        let vrai = f[3] != 0;
                        let bpp = f[0];
                        if vrai && matches!(bpp, 8 | 16 | 32) {
                            self.fmt = Format {
                                bpp,
                                gros_boutiste: f[2] != 0,
                                rmax: u16::from_be_bytes([f[4], f[5]]),
                                gmax: u16::from_be_bytes([f[6], f[7]]),
                                bmax: u16::from_be_bytes([f[8], f[9]]),
                                rs: f[10],
                                gs: f[11],
                                bs: f[12],
                            };
                        }
                        self.complet = true;
                        20
                    }
                    2 => {
                        if n < 4 {
                            return 0;
                        }
                        let k = u16::from_be_bytes([b[2], b[3]]) as usize;
                        let total = 4 + 4 * k;
                        if total > self.entree.len() {
                            // liste trop longue : on garde ce qu'on a vu et on ignore le reste
                            self.a_ignorer = total - n;
                            self.scanner_encodages(&b[4..n]);
                            return n;
                        }
                        if n < total {
                            return 0;
                        }
                        self.scanner_encodages(&b[4..total]);
                        total
                    }
                    3 => {
                        if n < 10 {
                            return 0;
                        }
                        self.demande = true;
                        if b[1] == 0 {
                            self.complet = true;
                        }
                        10
                    }
                    4 => {
                        if n < 8 {
                            return 0;
                        }
                        if b[1] != 0 {
                            let ks = u32::from_be_bytes([b[4], b[5], b[6], b[7]]);
                            if let Some(c) = keysym(ks) {
                                inj.injecter(1, c as u32, 0, 0);
                            }
                        }
                        8
                    }
                    5 => {
                        if n < 6 {
                            return 0;
                        }
                        let m = b[1];
                        let x = u16::from_be_bytes([b[2], b[3]]) as i32;
                        let y = u16::from_be_bytes([b[4], b[5]]) as i32;
                        let nouveaux = m & !self.boutons;
                        let molette: i8 = if nouveaux & 8 != 0 { 1 } else if nouveaux & 16 != 0 { -1 } else { 0 };
                        let boutons = (m & 1) | ((m >> 2) & 1) << 1 | ((m >> 1) & 1) << 2;
                        self.boutons = m;
                        inj.injecter(3, boutons as u32 | (molette as u8 as u32) << 8, x, y);
                        6
                    }
                    6 => {
                        if n < 8 {
                            return 0;
                        }
                        let l = u32::from_be_bytes([b[4], b[5], b[6], b[7]]) as usize;
                        self.a_ignorer = l;
                        8
                    }
                    _ => {
                        // message inconnu : désynchronisation, on vide
                        n
                    }
                }
            }
        }
    }

    fn scanner_encodages(&mut self, l: &[u8]) {
        for e in l.chunks_exact(4) {
            if i32::from_be_bytes([e[0], e[1], e[2], e[3]]) == 5 {
                self.hextile = true;
            }
        }
    }

    /// Prochain morceau à envoyer (au plus `max` octets) ; prépare une mise à
    /// jour de l'image si le client en attend une et que l'écran a changé.
    pub fn sortie(&mut self, out: &mut [u8]) -> usize {
        if self.deb == self.fin {
            self.deb = 0;
            self.fin = 0;
            if self.etat == 3 && self.demande {
                self.preparer();
            }
        }
        let k = (self.fin - self.deb).min(out.len());
        unsafe { core::ptr::copy_nonoverlapping(self.file.add(self.deb), out.as_mut_ptr(), k) };
        self.deb += k;
        k
    }

    fn pixel(&self, c: u32, o: &mut [u8; 4]) -> usize {
        let f = &self.fmt;
        if *f == NATIF {
            *o = c.to_le_bytes();
            return 4;
        }
        let (r, g, b) = ((c >> 16) & 255, (c >> 8) & 255, c & 255);
        let v = (r * f.rmax as u32 / 255) << f.rs | (g * f.gmax as u32 / 255) << f.gs | (b * f.bmax as u32 / 255) << f.bs;
        match f.bpp {
            8 => {
                o[0] = v as u8;
                1
            }
            16 => {
                let x = if f.gros_boutiste { (v as u16).to_be_bytes() } else { (v as u16).to_le_bytes() };
                o[..2].copy_from_slice(&x);
                2
            }
            _ => {
                *o = if f.gros_boutiste { v.to_be_bytes() } else { v.to_le_bytes() };
                4
            }
        }
    }

    fn preparer(&mut self) {
        let c = unsafe { self.compteur.read_volatile() };
        if c & 1 != 0 {
            return; // copie en cours côté bureau
        }
        if !self.complet && c == self.compteur_vu {
            return;
        }
        let (bw, bh) = ((self.w + BLOC - 1) / BLOC, (self.h + BLOC - 1) / BLOC);
        // blocs modifiés
        let mut sales = [0u64; 64]; // jusqu'à 4096 blocs
        let mut nb = 0u32;
        for by in 0..bh {
            for bx in 0..bw {
                let k = (by * bw + bx) as usize;
                if k >= 4096 {
                    continue;
                }
                if self.complet || self.bloc_change(bx, by) {
                    sales[k / 64] |= 1 << (k % 64);
                    nb += 1;
                }
            }
        }
        // image modifiée pendant la comparaison : on recommencera
        let c2 = unsafe { self.compteur.read_volatile() };
        if c2 != c {
            return;
        }
        self.compteur_vu = c;
        self.complet = false;
        if nb == 0 {
            return;
        }
        self.demande = false;
        self.u8(0);
        self.u8(0);
        self.u16(nb as u16);
        for by in 0..bh {
            for bx in 0..bw {
                let k = (by * bw + bx) as usize;
                if k < 4096 && sales[k / 64] & (1 << (k % 64)) != 0 {
                    self.envoyer_bloc(bx * BLOC, by * BLOC);
                }
            }
        }
    }

    fn bloc_change(&self, bx: i32, by: i32) -> bool {
        let (x0, y0) = (bx * BLOC, by * BLOC);
        let l = BLOC.min(self.w - x0) as usize;
        for y in y0..(y0 + BLOC).min(self.h) {
            let o = (y * self.w + x0) as usize;
            unsafe {
                let a = core::slice::from_raw_parts(self.ecran.add(o), l);
                let b = core::slice::from_raw_parts(self.prec.add(o), l);
                if a != b {
                    return true;
                }
            }
        }
        false
    }

    fn envoyer_bloc(&mut self, x0: i32, y0: i32) {
        let (w, h) = (BLOC.min(self.w - x0), BLOC.min(self.h - y0));
        // mémorise ce qui est envoyé
        for y in y0..y0 + h {
            let o = (y * self.w + x0) as usize;
            unsafe { core::ptr::copy_nonoverlapping(self.ecran.add(o), self.prec.add(o), w as usize) };
        }
        self.u16(x0 as u16);
        self.u16(y0 as u16);
        self.u16(w as u16);
        self.u16(h as u16);
        let mut p = [0u8; 4];
        if !self.hextile {
            self.u32(0); // brut
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let c = unsafe { *self.prec.add((y * self.w + x) as usize) };
                    let k = self.pixel(c, &mut p);
                    self.ecrire(&p[..k]);
                }
            }
            return;
        }
        self.u32(5); // Hextile
        let mut ty = y0;
        while ty < y0 + h {
            let th = 16.min(y0 + h - ty);
            let mut tx = x0;
            while tx < x0 + w {
                let tw = 16.min(x0 + w - tx);
                let premier = unsafe { *self.prec.add((ty * self.w + tx) as usize) };
                let mut uni = true;
                'v: for y in ty..ty + th {
                    for x in tx..tx + tw {
                        if unsafe { *self.prec.add((y * self.w + x) as usize) } != premier {
                            uni = false;
                            break 'v;
                        }
                    }
                }
                if uni {
                    self.u8(2); // fond seul
                    let k = self.pixel(premier, &mut p);
                    self.ecrire(&p[..k]);
                } else {
                    self.u8(1); // brut
                    for y in ty..ty + th {
                        for x in tx..tx + tw {
                            let c = unsafe { *self.prec.add((y * self.w + x) as usize) };
                            let k = self.pixel(c, &mut p);
                            self.ecrire(&p[..k]);
                        }
                    }
                }
                tx += 16;
            }
            ty += 16;
        }
    }
}

/// Keysym X11 → caractère de R OS (touches spéciales en zone privée U+E00x).
fn keysym(k: u32) -> Option<char> {
    Some(match k {
        0x20..=0x7E | 0xA0..=0xFF => char::from_u32(k)?,
        0xFF08 => '\x08',
        0xFF09 => '\t',
        0xFF0D | 0xFF8D => '\n',
        0xFF1B => '\x1b',
        0xFFFF => '\x7f',
        0xFF51 => '\u{E005}',
        0xFF52 => '\u{E001}',
        0xFF53 => '\u{E006}',
        0xFF54 => '\u{E002}',
        0xFF55 => '\u{E003}',
        0xFF56 => '\u{E004}',
        0xFF50 => '\u{E007}',
        0xFF57 => '\u{E008}',
        0x01..=0x1A => char::from_u32(k)?,
        0x20AC => '€',
        0x1000000..=0x110FFFF => char::from_u32(k - 0x100_0000)?,
        _ => return None,
    })
}
