//! Polices vectorielles pré-rendues (atlas générés par build.rs) et dessin de
//! texte lissé : chaque pixel du caractère porte une couverture 0-255, mélangée
//! à la couleur du fond. Positionnement au 1/64 de pixel.

use crate::dessin::Toile;

pub struct Glyphe {
    pub l: u16,
    pub h: u16,
    pub x: i16,
    pub y: i16,
    pub avance: i32, // 1/64 de pixel
    pub off: u32,
}

pub struct Police {
    pub montee: i32,
    pub hauteur_ligne: i32,
    pub glyphes: &'static [(char, Glyphe)],
    pub data: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/polices.rs"));

impl Police {
    pub fn glyphe(&self, c: char) -> Option<&Glyphe> {
        self.glyphes.binary_search_by(|(k, _)| k.cmp(&c)).ok().map(|i| &self.glyphes[i].1)
    }

    /// Largeur d'un texte en pixels.
    pub fn largeur(&self, s: &str) -> i32 {
        let mut x = 0;
        for c in s.chars() {
            if let Some(g) = self.glyphe(c).or_else(|| self.glyphe('?')) {
                x += g.avance;
            }
        }
        (x + 32) / 64
    }
}

/// Mélange `c` sur `d` avec une couverture `a` (0-255).
#[inline(always)]
pub fn melange(d: u32, c: u32, a: u32) -> u32 {
    if a == 0 {
        return d;
    }
    if a >= 255 {
        return c;
    }
    // Décalage de 8 bits (et non division par 255) : chaque canal reste séparé,
    // aucune retenue ne déborde sur le canal voisin.
    let a = a + (a >> 7); // 0..255 → 0..256
    let rb = (((d & 0xFF00FF) * (256 - a) + (c & 0xFF00FF) * a) >> 8) & 0xFF00FF;
    let g = (((d & 0x00FF00) * (256 - a) + (c & 0x00FF00) * a) >> 8) & 0x00FF00;
    rb | g
}

impl Toile {
    /// Texte lissé ; `y` est la ligne de base. Renvoie la largeur dessinée.
    /// Coupe le texte à `max_l` pixels (avec « … »).
    pub fn ecrire(&mut self, x: i32, y: i32, s: &str, couleur: u32, p: &Police, max_l: i32) -> i32 {
        let mut pos = x * 64;
        let fin = (x + max_l) * 64;
        let ell = p.glyphe('…').map(|g| g.avance).unwrap_or(0);
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            let Some(g) = p.glyphe(c).or_else(|| p.glyphe('?')) else { continue };
            if pos + g.avance > fin || (chars.peek().is_some() && pos + g.avance + ell > fin && self.largeur_reste(&mut chars.clone(), p) + pos + g.avance > fin) {
                if let Some(e) = p.glyphe('…') {
                    self.glyphe(pos, y, e, couleur, p);
                }
                break;
            }
            self.glyphe(pos, y, g, couleur, p);
            pos += g.avance;
        }
        (pos - x * 64 + 32) / 64
    }

    fn largeur_reste(&self, it: &mut core::iter::Peekable<core::str::Chars>, p: &Police) -> i32 {
        it.map(|c| p.glyphe(c).map(|g| g.avance).unwrap_or(0)).sum()
    }

    fn glyphe(&mut self, pos64: i32, base: i32, g: &Glyphe, couleur: u32, p: &Police) {
        let gx = (pos64 + 32) / 64 + g.x as i32;
        let gy = base - (g.y as i32 + g.h as i32);
        let (l, h) = (g.l as i32, g.h as i32);
        for yy in 0..h {
            let sy = gy + yy;
            if sy < 0 || sy >= self.h {
                continue;
            }
            let ligne = unsafe { self.px.add((sy * self.w) as usize) };
            let src = &p.data[g.off as usize + (yy * l) as usize..];
            for xx in 0..l {
                let sx = gx + xx;
                if sx < 0 || sx >= self.w {
                    continue;
                }
                let a = src[xx as usize] as u32;
                if a != 0 {
                    unsafe {
                        let d = ligne.add(sx as usize);
                        *d = melange(*d, couleur, a);
                    }
                }
            }
        }
    }
}
