//! Calculatrice de bureau. Poignée 0 = fenêtre.

#![no_std]
#![no_main]

use ros_user::fenetre::{EV_CLIC, EV_TAILLE, Fenetre};
use ros_user::police::{PETIT, TITRE, UI, UI_GRAS};
use ros_user::{self as sys, EV_KEY};

const FOND: u32 = 0x1C1C1E;
const TOUCHE: u32 = 0x3A3A3C;
const OP: u32 = 0xFF9F0A;
const TEXTE: u32 = 0xF2F2F7;
const DOUX: u32 = 0x8E8E93;

const TOUCHES: [&str; 24] = [
    "MC", "MR", "M+", "M−",
    "C", "±", "%", "÷",
    "7", "8", "9", "×",
    "4", "5", "6", "−",
    "1", "2", "3", "+",
    "0", ".", "⌫", "=",
];

struct Calc {
    f: Fenetre,
    aff: [u8; 24],
    n: usize,
    acc: i64,
    op: u8,
    frais: bool,
    erreur: bool,
    mem: i64,
    mem_on: bool,
}

const ECH: i64 = 1_000_000;

fn parse(s: &str) -> i64 {
    let mut v: i64 = 0;
    let mut frac: i64 = 0;
    let mut div: i64 = 1;
    let mut neg = false;
    let mut point = false;
    for (i, c) in s.chars().enumerate() {
        if i == 0 && c == '-' {
            neg = true;
            continue;
        }
        if c == '.' {
            point = true;
            continue;
        }
        let Some(d) = c.to_digit(10) else { continue };
        if point {
            if div < ECH {
                div *= 10;
                frac = frac * 10 + d as i64;
            }
        } else if v < 1_000_000_000 {
            v = v * 10 + d as i64;
        }
    }
    let r = v * ECH + frac * (ECH / div);
    if neg { -r } else { r }
}

fn ecrire_nb(buf: &mut [u8; 24], v: i64) -> usize {
    if v == i64::MIN {
        buf[..6].copy_from_slice(b"erreur");
        return 6;
    }
    let neg = v < 0;
    let x = if neg { -v } else { v };
    let entier = (x / ECH) as u64;
    let mut frac = (x % ECH) as u64;
    let mut tmp = [0u8; 24];
    let mut n = 0;
    let mut e = entier;
    if e == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        let mut d = [0u8; 20];
        let mut k = 0;
        while e > 0 {
            d[k] = b'0' + (e % 10) as u8;
            e /= 10;
            k += 1;
        }
        while k > 0 {
            k -= 1;
            tmp[n] = d[k];
            n += 1;
        }
    }
    if frac > 0 {
        tmp[n] = b'.';
        n += 1;
        let mut digits = [0u8; 6];
        for i in (0..6).rev() {
            digits[i] = b'0' + (frac % 10) as u8;
            frac /= 10;
        }
        let mut last = 6;
        while last > 0 && digits[last - 1] == b'0' {
            last -= 1;
        }
        tmp[n..n + last].copy_from_slice(&digits[..last]);
        n += last;
    }
    let mut o = 0;
    if neg {
        buf[0] = b'-';
        o = 1;
    }
    buf[o..o + n.min(24 - o)].copy_from_slice(&tmp[..n.min(24 - o)]);
    o + n.min(24 - o)
}

impl Calc {
    fn texte(&self) -> &str {
        core::str::from_utf8(&self.aff[..self.n]).unwrap_or("0")
    }

    fn poser(&mut self, s: &str) {
        self.n = s.len().min(24);
        self.aff[..self.n].copy_from_slice(&s.as_bytes()[..self.n]);
    }

    fn valeur(&self) -> i64 {
        parse(self.texte())
    }

    fn appliquer(&mut self) {
        let b = self.valeur();
        let r = match self.op {
            b'+' => self.acc.saturating_add(b),
            b'-' => self.acc.saturating_sub(b),
            b'*' => self.acc.saturating_mul(b) / ECH,
            b'/' => {
                if b == 0 {
                    self.erreur = true;
                    self.poser("erreur");
                    return;
                }
                self.acc.saturating_mul(ECH) / b
            }
            _ => b,
        };
        self.n = ecrire_nb(&mut self.aff, r);
        self.acc = r;
        self.frais = true;
    }

    fn touche(&mut self, c: char) {
        if self.erreur && c != 'c' && c != 'C' && c != '\u{1b}' {
            return;
        }
        match c {
            '0'..='9' => {
                if self.frais || self.texte() == "0" {
                    self.n = 0;
                    self.frais = false;
                    self.erreur = false;
                }
                if self.n < 18 {
                    self.aff[self.n] = c as u8;
                    self.n += 1;
                }
            }
            '.' | ',' => {
                if self.frais {
                    self.poser("0");
                    self.frais = false;
                }
                if !self.texte().contains('.') && self.n < 18 {
                    self.aff[self.n] = b'.';
                    self.n += 1;
                }
            }
            '+' | '-' | '*' | '/' | 'x' | 'X' => {
                if !self.frais && self.op != 0 {
                    self.appliquer();
                } else {
                    self.acc = self.valeur();
                }
                self.op = match c {
                    'x' | 'X' => b'*',
                    x => x as u8,
                };
                self.frais = true;
            }
            '\n' | '=' => {
                self.appliquer();
                self.op = 0;
            }
            '\x08' => {
                if self.n > 0 && !self.frais {
                    self.n -= 1;
                    if self.n == 0 {
                        self.poser("0");
                    }
                }
            }
            'c' | 'C' | '\u{1b}' => {
                self.poser("0");
                self.acc = 0;
                self.op = 0;
                self.frais = true;
                self.erreur = false;
            }
            _ => {}
        }
    }

    fn action(&mut self, lib: &str) {
        match lib {
            "C" => self.touche('C'),
            "MC" => {
                self.mem = 0;
                self.mem_on = false;
            }
            "MR" => {
                if self.mem_on {
                    self.n = ecrire_nb(&mut self.aff, self.mem);
                    self.frais = true;
                    self.erreur = false;
                }
            }
            "M+" => {
                self.mem = self.mem.saturating_add(self.valeur());
                self.mem_on = true;
                self.frais = true;
            }
            "M−" => {
                self.mem = self.mem.saturating_sub(self.valeur());
                self.mem_on = true;
                self.frais = true;
            }
            "±" => {
                let v = -self.valeur();
                self.n = ecrire_nb(&mut self.aff, v);
            }
            "%" => {
                let v = self.valeur() / 100;
                self.n = ecrire_nb(&mut self.aff, v);
            }
            "÷" => self.touche('/'),
            "×" => self.touche('*'),
            "−" => self.touche('-'),
            "+" => self.touche('+'),
            "=" => self.touche('='),
            "⌫" => self.touche('\x08'),
            "." => self.touche('.'),
            d => {
                if let Some(c) = d.chars().next() {
                    self.touche(c);
                }
            }
        }
    }

    fn geom(&self) -> (i32, i32, i32, i32) {
        let w = self.f.toile.w;
        let h = self.f.toile.h;
        (12, 78, (w - 36) / 4, ((h - 100) / 6).max(26))
    }

    fn clic(&mut self, x: i32, y: i32) {
        let (x0, y0, cw, ch) = self.geom();
        if y < y0 {
            return;
        }
        let c = (x - x0) / (cw + 4);
        let r = (y - y0) / (ch + 4);
        if (0..4).contains(&c) && (0..6).contains(&r) {
            self.action(TOUCHES[(r * 4 + c) as usize]);
        }
    }

    fn dessiner(&mut self) {
        let (w, h) = (self.f.toile.w, self.f.toile.h);
        let t = &mut self.f.toile;
        t.rect(0, 0, w, h, FOND);
        t.ecrire(16, 24, if self.mem_on { "Calculatrice  M" } else { "Calculatrice" }, DOUX, &PETIT, 200);
        let s = core::str::from_utf8(&self.aff[..self.n]).unwrap_or("0");
        let lw = TITRE.largeur(s);
        t.ecrire((w - 16 - lw).max(16), 62, s, TEXTE, &TITRE, w - 32);
        let (x0, y0, cw, ch) = {
            let w = self.f.toile.w;
            let h = self.f.toile.h;
            (12, 78, (w - 36) / 4, ((h - 100) / 6).max(26))
        };
        let t = &mut self.f.toile;
        for (i, lib) in TOUCHES.iter().enumerate() {
            let c = (i % 4) as i32;
            let r = (i / 4) as i32;
            let x = x0 + c * (cw + 4);
            let y = y0 + r * (ch + 4);
            let fond = if matches!(*lib, "÷" | "×" | "−" | "+" | "=") {
                OP
            } else if matches!(*lib, "MC" | "MR" | "M+" | "M−") {
                0x48484A
            } else {
                TOUCHE
            };
            t.rect_arrondi(x, y, cw, ch, 8, fond, 255);
            let lw = UI_GRAS.largeur(lib);
            t.ecrire(x + (cw - lw) / 2, y + ch / 2 + 6, lib, TEXTE, &UI_GRAS, cw);
        }
        let _ = UI;
        self.f.presenter();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let Some(f) = Fenetre::ouvrir(0, "Calculatrice", 280, 460) else { sys::exit(1) };
    let mut c = Calc { f, aff: [0; 24], n: 1, acc: 0, op: 0, frais: true, erreur: false, mem: 0, mem_on: false };
    c.aff[0] = b'0';
    c.dessiner();
    loop {
        let mut change = false;
        while let Some(e) = c.f.evenement() {
            match e.kind {
                EV_KEY => {
                    if let Some(ch) = char::from_u32(e.a) {
                        c.touche(ch);
                        change = true;
                    }
                }
                EV_CLIC => {
                    c.clic(e.dx, e.dy);
                    change = true;
                }
                EV_TAILLE => {
                    c.f.redimensionner(e.dx, e.dy);
                    change = true;
                }
                _ => {}
            }
        }
        if change {
            c.dessiner();
        }
        sys::sleep_ms(20);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    sys::exit(101)
}
