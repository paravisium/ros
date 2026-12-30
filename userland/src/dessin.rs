//! Dessin en mémoire : rectangles, texte (police 8×8 agrandie ×2), copie rapide.
//! Partagé par le bureau et les applications graphiques.

use font8x8::UnicodeFonts;

pub const CW: i32 = 16;
pub const CH: i32 = 18;

pub struct Toile {
    pub px: *mut u32,
    pub w: i32,
    pub h: i32,
}

impl Toile {
    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) {
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = ((x + w).min(self.w), (y + h).min(self.h));
        for yy in y0..y1 {
            let row = unsafe { self.px.add((yy * self.w) as usize) };
            for xx in x0..x1 {
                unsafe { *row.add(xx as usize) = c };
            }
        }
    }

    pub fn cadre(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) {
        self.rect(x, y, w, 1, c);
        self.rect(x, y + h - 1, w, 1, c);
        self.rect(x, y, 1, h, c);
        self.rect(x + w - 1, y, 1, h, c);
    }

    pub fn car(&mut self, x: i32, y: i32, ch: char, c: u32) {
        let alt = match ch {
            'œ' => Some(['o', 'e']),
            '—' | '–' => Some(['-', '\0']),
            '→' => Some(['-', '>']),
            '…' => Some(['.', '.']),
            '’' => Some(['\'', '\0']),
            _ => None,
        };
        if let Some(a) = alt {
            self.car(x, y, a[0], c);
            if a[1] != '\0' {
                self.car(x + CW, y, a[1], c);
            }
            return;
        }
        let Some(bits) = font8x8::BASIC_FONTS.get(ch).or_else(|| font8x8::LATIN_FONTS.get(ch)) else { return };
        for (gy, row) in bits.iter().enumerate() {
            for gx in 0..8 {
                if row & (1 << gx) != 0 {
                    self.rect(x + gx * 2, y + gy as i32 * 2, 2, 2, c);
                }
            }
        }
    }

    /// Texte sur une ligne, coupé à `max` caractères. Renvoie la largeur dessinée.
    pub fn texte(&mut self, x: i32, y: i32, s: &str, c: u32, max: usize) -> i32 {
        let mut n = 0;
        for ch in s.chars() {
            if n >= max {
                break;
            }
            let large = matches!(ch, 'œ' | '→');
            self.car(x + n as i32 * CW, y, ch, c);
            n += if large { 2 } else { 1 };
        }
        n as i32 * CW
    }
}

/// Copie rapide de mots de 32 bits.
pub unsafe fn copie32(dst: *mut u32, src: *const u32, n: usize) {
    unsafe {
        core::arch::asm!("rep movsd", inout("rcx") n => _, inout("rdi") dst => _, inout("rsi") src => _, options(nostack));
    }
}


// ---------------------------------------------------------------------------
// Primitives lissées (style « macOS ») : transparence, coins arrondis, cercles,
// ombres douces, flou. Tout en arithmétique entière.
// ---------------------------------------------------------------------------

use crate::police::melange;

impl Toile {
    #[inline(always)]
    pub fn point(&mut self, x: i32, y: i32, c: u32, a: u32) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            unsafe {
                let p = self.px.add((y * self.w + x) as usize);
                *p = melange(*p, c, a);
            }
        }
    }

    /// Rectangle semi-transparent (a : 0-255).
    pub fn rect_alpha(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32, a: u32) {
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = ((x + w).min(self.w), (y + h).min(self.h));
        for yy in y0..y1 {
            let row = unsafe { self.px.add((yy * self.w) as usize) };
            for xx in x0..x1 {
                unsafe {
                    let p = row.add(xx as usize);
                    *p = melange(*p, c, a);
                }
            }
        }
    }

    /// Couverture (0-255) d'un pixel de coin : (dx, dy) = distance entière du
    /// pixel au centre du quart de cercle, r = rayon. Sur-échantillonnage 4×4 :
    /// sous-point (sx, sy) à (dx + (2sx+1)/8, dy + (2sy+1)/8).
    fn couverture_coin(dx: i32, dy: i32, r: i32) -> u32 {
        let r8 = 8 * r;
        let mut n = 0;
        for sy in 0..4 {
            let fy = 8 * dy + 2 * sy + 1;
            for sx in 0..4 {
                let fx = 8 * dx + 2 * sx + 1;
                if fx * fx + fy * fy <= r8 * r8 {
                    n += 1;
                }
            }
        }
        n * 255 / 16
    }

    /// Rectangle à coins arrondis lissés, opaque ou semi-transparent.
    pub fn rect_arrondi(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, c: u32, a: u32) {
        let r = r.min(w / 2).min(h / 2).max(0);
        for yy in 0..h {
            if y + yy < 0 || y + yy >= self.h {
                continue;
            }
            // distance verticale au centre du coin le plus proche
            let dy = if yy < r { r - 1 - yy } else if yy >= h - r { yy - (h - r) } else { -1 };
            if dy < 0 {
                if a >= 255 {
                    self.rect(x, y + yy, w, 1, c);
                } else {
                    self.rect_alpha(x, y + yy, w, 1, c, a);
                }
                continue;
            }
            for xx in 0..w {
                let dx = if xx < r { r - 1 - xx } else if xx >= w - r { xx - (w - r) } else { -1 };
                let cov = if dx < 0 { 255 } else { Self::couverture_coin(dx, dy, r) };
                if cov > 0 {
                    self.point(x + xx, y + yy, c, cov * a / 255);
                }
            }
        }
    }

    /// Disque lissé de centre (cx, cy) et de diamètre `d` (pixels).
    pub fn disque(&mut self, x: i32, y: i32, d: i32, c: u32) {
        self.rect_arrondi(x, y, d, d, d / 2, c, 255);
    }

    /// Ombre douce sous un rectangle arrondi : anneaux de plus en plus pâles.
    pub fn ombre(&mut self, x: i32, y: i32, w: i32, h: i32, taille: i32, force: u32) {
        for i in (1..=taille).rev() {
            let t = (taille - i + 1) as u32;
            let a = force * t * t / (taille * taille) as u32 / 3;
            if a == 0 {
                continue;
            }
            let (ox, oy, ow, oh) = (x - i, y - i + taille / 3, w + 2 * i, h + 2 * i);
            self.rect_alpha(ox + i, oy, ow - 2 * i, 1, 0, a);
            self.rect_alpha(ox + i, oy + oh - 1, ow - 2 * i, 1, 0, a);
            self.rect_alpha(ox, oy + i, 1, oh - 2 * i, 0, a);
            self.rect_alpha(ox + ow - 1, oy + i, 1, oh - 2 * i, 0, a);
        }
    }

    /// Dessine une image ARGB redimensionnée dans le rectangle (x, y, w, h),
    /// découpée à la toile. `clip` limite encore la zone visible.
    pub fn image(&mut self, x: i32, y: i32, w: i32, h: i32, src: &[u32], sw: i32, sh: i32, clip: (i32, i32, i32, i32)) {
        if w <= 0 || h <= 0 || sw <= 0 || sh <= 0 || src.len() < (sw * sh) as usize {
            return;
        }
        let (cx0, cy0, cx1, cy1) = clip;
        let x0 = x.max(0).max(cx0);
        let y0 = y.max(0).max(cy0);
        let x1 = (x + w).min(self.w).min(cx1);
        let y1 = (y + h).min(self.h).min(cy1);
        for yy in y0..y1 {
            let sy = ((yy - y) as i64 * sh as i64 / h as i64) as i32;
            let row = unsafe { self.px.add((yy * self.w) as usize) };
            for xx in x0..x1 {
                let sx = ((xx - x) as i64 * sw as i64 / w as i64) as i32;
                let p = src[(sy * sw + sx) as usize];
                let a = p >> 24;
                if a == 0 {
                    continue;
                }
                unsafe {
                    let d = row.add(xx as usize);
                    *d = if a >= 255 { p & 0xFFFFFF } else { melange(*d, p & 0xFFFFFF, a) };
                }
            }
        }
    }

    /// Copie une zone d'une autre image en la floutant (trois flous en boîte).
    pub fn flou_depuis(&mut self, src: *const u32, x: i32, y: i32, w: i32, h: i32, rayon: i32) {
        let (x0, y0, x1, y1) = (x.max(0), y.max(0), (x + w).min(self.w), (y + h).min(self.h));
        for yy in y0..y1 {
            unsafe { copie32(self.px.add((yy * self.w + x0) as usize), src.add((yy * self.w + x0) as usize), (x1 - x0) as usize) };
        }
        if rayon == 0 {
            return;
        }
        for _ in 0..3 {
            // horizontal
            for yy in y0..y1 {
                let row = unsafe { self.px.add((yy * self.w) as usize) };
                let mut acc = [0u32; 3];
                let mut buf = [0u32; 4096];
                let n = (x1 - x0) as usize;
                for k in 0..n.min(4096) {
                    buf[k] = unsafe { *row.add(x0 as usize + k) };
                }
                let get = |k: i32| buf[k.clamp(0, n as i32 - 1) as usize];
                for k in -rayon..=rayon {
                    let p = get(k);
                    acc[0] += (p >> 16) & 255;
                    acc[1] += (p >> 8) & 255;
                    acc[2] += p & 255;
                }
                let d = (2 * rayon + 1) as u32;
                for k in 0..n as i32 {
                    unsafe { *row.add((x0 + k) as usize) = ((acc[0] / d) << 16) | ((acc[1] / d) << 8) | (acc[2] / d) };
                    let (pa, pb) = (get(k - rayon), get(k + rayon + 1));
                    acc[0] = acc[0] + ((pb >> 16) & 255) - ((pa >> 16) & 255);
                    acc[1] = acc[1] + ((pb >> 8) & 255) - ((pa >> 8) & 255);
                    acc[2] = acc[2] + (pb & 255) - (pa & 255);
                }
            }
            // vertical
            for xx in x0..x1 {
                let mut col = [0u32; 2048];
                let n = (y1 - y0) as usize;
                for k in 0..n.min(2048) {
                    col[k] = unsafe { *self.px.add(((y0 + k as i32) * self.w + xx) as usize) };
                }
                let get = |k: i32| col[k.clamp(0, n as i32 - 1) as usize];
                let mut acc = [0u32; 3];
                for k in -rayon..=rayon {
                    let p = get(k);
                    acc[0] += (p >> 16) & 255;
                    acc[1] += (p >> 8) & 255;
                    acc[2] += p & 255;
                }
                let d = (2 * rayon + 1) as u32;
                for k in 0..n as i32 {
                    unsafe { *self.px.add(((y0 + k) * self.w + xx) as usize) = ((acc[0] / d) << 16) | ((acc[1] / d) << 8) | (acc[2] / d) };
                    let (pa, pb) = (get(k - rayon), get(k + rayon + 1));
                    acc[0] = acc[0] + ((pb >> 16) & 255) - ((pa >> 16) & 255);
                    acc[1] = acc[1] + ((pb >> 8) & 255) - ((pa >> 8) & 255);
                    acc[2] = acc[2] + (pb & 255) - (pa & 255);
                }
            }
        }
    }
}
