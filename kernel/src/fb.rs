//! Console texte sur le framebuffer UEFI (GOP) fourni par Limine.
//! Police 8x8 agrandie x2 → cellules 16x16. 32 bits par pixel uniquement.

use crate::limine::Framebuffer;
use font8x8::UnicodeFonts;

const SCALE: usize = 2;
const CW: usize = 8 * SCALE;
const CH: usize = 8 * SCALE;
/// Marge en pixels : certains écrans rognent les bords de l'image (overscan).
const MARGIN_X: usize = 48;
const MARGIN_Y: usize = 32;

pub struct FbConsole {
    base: *mut u32,
    width: usize,
    height: usize,
    stride: usize, // en pixels
    cols: usize,
    rows: usize,
    col: usize,
    row: usize,
    fg: u32,
    bg: u32,
}

impl FbConsole {
    pub fn new(fb: &Framebuffer) -> Option<Self> {
        if fb.bpp != 32 || fb.address.is_null() {
            return None;
        }
        let pack = |r: u32, g: u32, b: u32| (r << fb.red_shift) | (g << fb.green_shift) | (b << fb.blue_shift);
        let (width, height) = (fb.width as usize, fb.height as usize);
        let mut c = Self {
            base: fb.address as *mut u32,
            width,
            height,
            stride: fb.pitch as usize / 4,
            cols: (width - 2 * MARGIN_X) / CW,
            rows: (height - 2 * MARGIN_Y) / CH,
            col: 0,
            row: 0,
            fg: pack(0xE6, 0xE6, 0xE6),
            bg: pack(0x10, 0x12, 0x1A),
        };
        c.clear();
        Some(c)
    }

    pub fn clear(&mut self) {
        for y in 0..self.height {
            let line = unsafe { self.base.add(y * self.stride) };
            for x in 0..self.width {
                unsafe { line.add(x).write_volatile(self.bg) };
            }
        }
        self.col = 0;
        self.row = 0;
    }

    fn glyph(&mut self, c: char) {
        let bits = font8x8::BASIC_FONTS
            .get(c)
            .or_else(|| font8x8::LATIN_FONTS.get(c))
            .unwrap_or([0x7E, 0x42, 0x42, 0x42, 0x42, 0x42, 0x7E, 0]);
        let (x0, y0) = (MARGIN_X + self.col * CW, MARGIN_Y + self.row * CH);
        for (gy, row) in bits.iter().enumerate() {
            for sy in 0..SCALE {
                let line = unsafe { self.base.add((y0 + gy * SCALE + sy) * self.stride + x0) };
                for gx in 0..8 {
                    let px = if row & (1 << gx) != 0 { self.fg } else { self.bg };
                    for sx in 0..SCALE {
                        unsafe { line.add(gx * SCALE + sx).write_volatile(px) };
                    }
                }
            }
        }
    }

    fn newline(&mut self) {
        self.col = 0;
        self.row += 1;
        if self.row < self.rows {
            return;
        }
        // Défilement d'une ligne de texte (zone utile seulement).
        let line_px = CH * self.stride;
        let top = MARGIN_Y * self.stride;
        let total = self.rows * line_px;
        unsafe {
            let base = self.base.add(top);
            core::ptr::copy(base.add(line_px), base, total - line_px);
            for i in total - line_px..total {
                base.add(i).write_volatile(self.bg);
            }
        }
        self.row = self.rows - 1;
    }

    pub fn put(&mut self, c: char) {
        // Caractères hors Latin-1 : équivalents ASCII.
        let alt: Option<&str> = match c {
            'œ' => Some("oe"),
            'Œ' => Some("OE"),
            '—' | '–' => Some("-"),
            '→' => Some("->"),
            '…' => Some("..."),
            '’' | '‘' => Some("'"),
            _ => None,
        };
        if let Some(s) = alt {
            for a in s.chars() {
                self.put(a);
            }
            return;
        }
        match c {
            '\n' => self.newline(),
            '\r' => self.col = 0,
            '\x0c' => self.clear(),
            '\x08' => {
                // Retour arrière : recule d'une case et l'efface.
                if self.col > 0 {
                    self.col -= 1;
                    self.glyph(' ');
                }
            }
            '\t' => {
                for _ in 0..4 - self.col % 4 {
                    self.put(' ');
                }
            }
            c => {
                if self.col >= self.cols {
                    self.newline();
                }
                self.glyph(c);
                self.col += 1;
            }
        }
    }
}
