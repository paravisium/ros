//! Valeurs CSS (longueurs, couleurs, calc/clamp, var()) et cascade :
//! chaque élément reçoit un style calculé (hérité + règles triées par
//! origine, !important, spécificité et ordre).

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use crate::css::{self, Decl, Index, Regle};
use crate::dom::Dom;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Aff {
    Aucun,
    Bloc,
    EnLigne,
    BlocEnLigne,
    Flex,
    FlexEnLigne,
    Grille,
    GrilleEnLigne,
    Liste,
    Table,
    Ligne,
    Groupe,
    Cellule,
}

/// Longueur : px + pourcentage (calc), auto ou none.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lon {
    Auto,
    Aucune,
    Val(f32, f32),
}

impl Lon {
    pub const ZERO: Lon = Lon::Val(0.0, 0.0);
    pub fn res(self, base: f32) -> f32 {
        match self {
            Lon::Val(a, p) => a + p * base / 100.0,
            _ => 0.0,
        }
    }
    pub fn est_val(self) -> bool {
        matches!(self, Lon::Val(..))
    }
    pub fn auto(self) -> bool {
        self == Lon::Auto
    }
    /// Valeur résolue sans base connue (pourcentage ignoré si non nul → None).
    pub fn fixe(self) -> Option<f32> {
        match self {
            Lon::Val(a, p) if p == 0.0 => Some(a),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Interligne {
    Normal,
    Facteur(f32),
    Px(f32),
}

#[derive(Clone)]
pub struct Style {
    // --- hérités
    pub couleur: u32, // ARGB
    pub taille: f32,
    pub poids: u16,
    pub mono: bool,
    pub interligne: Interligne,
    pub aligne: u8, // 0 gauche, 1 centre, 2 droite
    pub casse: u8,  // 0 aucune, 1 majuscules, 2 minuscules, 3 capitales
    pub blanc: u8,  // 0 normal, 1 nowrap, 2 pre, 3 pre-wrap
    pub souligne: bool,
    pub barre: bool,
    pub visible: bool,
    pub puce: u8, // 0 aucune, 1 disque, 2 cercle, 3 carré, 4 décimal, 5 a, 6 A
    pub vars: Rc<Vec<(String, String)>>,
    /// Couleur opaque derrière l'élément (pour mélanger les textes translucides).
    pub derriere: u32,
    // --- non hérités
    pub aff: Aff,
    pub hors_flux: bool,
    /// 0 static, 1 relative, 2 absolute, 3 fixed.
    pub position: u8,
    pub inset: [Lon; 4], // haut, droite, bas, gauche
    pub fond: u32,
    pub marge: [Lon; 4], // haut, droite, bas, gauche
    pub remb: [Lon; 4],
    pub bord: [f32; 4],
    pub bord_s: [bool; 4],
    pub bord_c: [Option<u32>; 4],
    pub rayon: Lon,
    pub l: Lon,
    pub h: Lon,
    pub l_max: Lon,
    pub l_min: Lon,
    pub h_min: Lon,
    pub boite_bord: bool,
    pub colonne: bool,
    pub enrouler: bool,
    pub justifier: u8, // 0 début, 1 centre, 2 fin, 3 space-between, 4 around, 5 evenly
    pub aligner: u8,   // 0 stretch, 1 début, 2 centre, 3 fin, 4 baseline
    pub aligner_soi: u8, // 255 = auto
    pub ecart: (Lon, Lon), // ligne, colonne
    pub croissance: f32,
    pub retrait: f32,
    pub base_flex: Lon,
    pub colonnes: Option<Rc<str>>,
    pub travee: u16, // 0 = 1 colonne, u16::MAX = toute la ligne
    pub fusion: bool,
    /// URL brute de `background-image` (résolue plus tard par le navigateur).
    pub fond_img: Option<String>,
}

impl Style {
    pub fn defaut() -> Self {
        Style {
            couleur: 0xFF00_0000,
            taille: 16.0,
            poids: 400,
            mono: false,
            interligne: Interligne::Normal,
            aligne: 0,
            casse: 0,
            blanc: 0,
            souligne: false,
            barre: false,
            visible: true,
            puce: 1,
            vars: Rc::new(Vec::new()),
            derriere: 0xFFFF_FFFF,
            aff: Aff::EnLigne,
            hors_flux: false,
            position: 0,
            inset: [Lon::Auto; 4],
            fond: 0,
            marge: [Lon::ZERO; 4],
            remb: [Lon::ZERO; 4],
            bord: [3.0; 4],
            bord_s: [false; 4],
            bord_c: [None; 4],
            rayon: Lon::ZERO,
            l: Lon::Auto,
            h: Lon::Auto,
            l_max: Lon::Aucune,
            l_min: Lon::Auto,
            h_min: Lon::Auto,
            boite_bord: false,
            colonne: false,
            enrouler: false,
            justifier: 0,
            aligner: 0,
            aligner_soi: 255,
            ecart: (Lon::ZERO, Lon::ZERO),
            croissance: 0.0,
            retrait: 1.0,
            base_flex: Lon::Auto,
            colonnes: None,
            travee: 0,
            fusion: false,
            fond_img: None,
        }
    }

    fn herite(p: &Style) -> Self {
        let mut s = Style::defaut();
        s.couleur = p.couleur;
        s.taille = p.taille;
        s.poids = p.poids;
        s.mono = p.mono;
        s.interligne = p.interligne;
        s.aligne = p.aligne;
        s.casse = p.casse;
        s.blanc = p.blanc;
        s.souligne = p.souligne;
        s.barre = p.barre;
        s.visible = p.visible;
        s.puce = p.puce;
        s.vars = p.vars.clone();
        s.derriere = p.derriere;
        s.fusion = p.fusion;
        s
    }

    /// Épaisseur effective d'un bord (0 si style none).
    pub fn bord_eff(&self, k: usize) -> f32 {
        if self.bord_s[k] { self.bord[k] } else { 0.0 }
    }

    pub fn hauteur_ligne(&self) -> f32 {
        match self.interligne {
            Interligne::Normal => self.taille * 1.2,
            Interligne::Facteur(f) => self.taille * f,
            Interligne::Px(p) => p,
        }
    }
}

pub struct Ctx {
    pub vw: f32,
    pub vh: f32,
    pub rem: f32,
}

// ---------------------------------------------------------------------------
// Valeurs
// ---------------------------------------------------------------------------

/// Découpe une valeur en jetons (espaces hors parenthèses et guillemets).
pub fn jetons(v: &str) -> Vec<&str> {
    let b = v.as_bytes();
    let mut out = Vec::new();
    let mut prof = 0;
    let mut deb = None;
    let mut q = 0u8;
    for (i, &c) in b.iter().enumerate() {
        if q != 0 {
            if c == q {
                q = 0;
            }
            continue;
        }
        match c {
            b'"' | b'\'' => {
                q = c;
                if deb.is_none() {
                    deb = Some(i);
                }
            }
            b'(' => {
                prof += 1;
                if deb.is_none() {
                    deb = Some(i);
                }
            }
            b')' => prof -= 1,
            _ if c.is_ascii_whitespace() && prof == 0 => {
                if let Some(d) = deb.take() {
                    out.push(&v[d..i]);
                }
            }
            _ => {
                if deb.is_none() {
                    deb = Some(i);
                }
            }
        }
    }
    if let Some(d) = deb {
        out.push(&v[d..]);
    }
    out
}

/// Valeur intermédiaire de calc() : px + % (+ nombre sans unité).
#[derive(Clone, Copy)]
struct V {
    px: f32,
    pct: f32,
    nu: bool,
}

struct Expr<'a> {
    b: &'a [u8],
    i: usize,
    em: f32,
    ctx: &'a Ctx,
}

impl Expr<'_> {
    fn blanc(&mut self) {
        while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn somme(&mut self) -> Option<V> {
        let mut v = self.produit()?;
        loop {
            let avant = self.i;
            self.blanc();
            if self.i < self.b.len() && (self.b[self.i] == b'+' || self.b[self.i] == b'-') && self.i + 1 < self.b.len() && self.b[self.i + 1].is_ascii_whitespace() {
                let moins = self.b[self.i] == b'-';
                self.i += 1;
                let w = self.produit()?;
                let s = if moins { -1.0 } else { 1.0 };
                v = V { px: v.px + s * w.px, pct: v.pct + s * w.pct, nu: v.nu && w.nu };
            } else {
                self.i = avant;
                return Some(v);
            }
        }
    }
    fn produit(&mut self) -> Option<V> {
        let mut v = self.terme()?;
        loop {
            let avant = self.i;
            self.blanc();
            if self.i < self.b.len() && (self.b[self.i] == b'*' || self.b[self.i] == b'/') {
                let div = self.b[self.i] == b'/';
                self.i += 1;
                let w = self.terme()?;
                if div {
                    if !w.nu || w.px == 0.0 {
                        return None;
                    }
                    v = V { px: v.px / w.px, pct: v.pct / w.px, nu: v.nu };
                } else if w.nu {
                    v = V { px: v.px * w.px, pct: v.pct * w.px, nu: v.nu };
                } else if v.nu {
                    v = V { px: w.px * v.px, pct: w.pct * v.px, nu: false };
                } else {
                    return None;
                }
            } else {
                self.i = avant;
                return Some(v);
            }
        }
    }
    fn args(&mut self) -> Option<Vec<V>> {
        let mut l = Vec::new();
        loop {
            l.push(self.somme()?);
            self.blanc();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b')') => {
                    self.i += 1;
                    return Some(l);
                }
                _ => return None,
            }
        }
    }
    fn terme(&mut self) -> Option<V> {
        self.blanc();
        let b = self.b;
        if self.i >= b.len() {
            return None;
        }
        if b[self.i] == b'(' {
            self.i += 1;
            let v = self.somme()?;
            self.blanc();
            if b.get(self.i) == Some(&b')') {
                self.i += 1;
            }
            return Some(v);
        }
        if b[self.i].is_ascii_alphabetic() {
            let d = self.i;
            while self.i < b.len() && (b[self.i].is_ascii_alphanumeric() || b[self.i] == b'-') {
                self.i += 1;
            }
            let nom = core::str::from_utf8(&b[d..self.i]).ok()?.to_ascii_lowercase();
            if b.get(self.i) != Some(&b'(') {
                return None;
            }
            self.i += 1;
            let l = self.args()?;
            let toutes_px = l.iter().all(|x| x.pct == 0.0);
            return Some(match nom.as_str() {
                "calc" => l[0],
                "min" if toutes_px => *l.iter().min_by(|a, b| a.px.total_cmp(&b.px))?,
                "max" if toutes_px => *l.iter().max_by(|a, b| a.px.total_cmp(&b.px))?,
                "clamp" if l.len() == 3 && toutes_px => V { px: l[1].px.max(l[0].px).min(l[2].px).max(l[0].px), pct: 0.0, nu: false },
                "min" | "max" => l[0],
                "clamp" if l.len() == 3 => l[1],
                _ => return None,
            });
        }
        // nombre + unité
        let d = self.i;
        if b[self.i] == b'+' || b[self.i] == b'-' {
            self.i += 1;
        }
        while self.i < b.len() && (b[self.i].is_ascii_digit() || b[self.i] == b'.') {
            self.i += 1;
        }
        if self.i < b.len() && (b[self.i] == b'e' || b[self.i] == b'E') && self.i + 1 < b.len() && (b[self.i + 1].is_ascii_digit() || b[self.i + 1] == b'-') {
            self.i += 2;
            while self.i < b.len() && b[self.i].is_ascii_digit() {
                self.i += 1;
            }
        }
        let n: f32 = core::str::from_utf8(&b[d..self.i]).ok()?.parse().ok()?;
        let du = self.i;
        while self.i < b.len() && (b[self.i].is_ascii_alphabetic() || b[self.i] == b'%') {
            self.i += 1;
        }
        let u = core::str::from_utf8(&b[du..self.i]).ok()?.to_ascii_lowercase();
        let c = self.ctx;
        Some(match u.as_str() {
            "" => V { px: n, pct: 0.0, nu: true },
            "%" => V { px: 0.0, pct: n, nu: false },
            _ => V { px: n * unite(&u, self.em, c)?, pct: 0.0, nu: false },
        })
    }
}

fn unite(u: &str, em: f32, c: &Ctx) -> Option<f32> {
    Some(match u {
        "px" => 1.0,
        "em" => em,
        "rem" => c.rem,
        "ch" | "ex" => em * 0.5,
        "pt" => 4.0 / 3.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "q" => 96.0 / 101.6,
        "vw" | "vi" | "svw" | "lvw" | "dvw" => c.vw / 100.0,
        "vh" | "vb" | "svh" | "lvh" | "dvh" => c.vh / 100.0,
        "vmin" => c.vw.min(c.vh) / 100.0,
        "vmax" => c.vw.max(c.vh) / 100.0,
        "lh" => em * 1.2,
        _ => return None,
    })
}

/// Longueur CSS (`em` = taille de police de référence).
pub fn lon(v: &str, em: f32, ctx: &Ctx) -> Option<Lon> {
    let v = v.trim();
    let low = v.to_ascii_lowercase();
    match low.as_str() {
        "auto" | "fit-content" | "max-content" | "min-content" | "stretch" | "-webkit-fill-available" | "-moz-available" => return Some(Lon::Auto),
        "none" => return Some(Lon::Aucune),
        "0" => return Some(Lon::ZERO),
        _ => {}
    }
    let mut e = Expr { b: low.as_bytes(), i: 0, em, ctx };
    let r = e.somme()?;
    e.blanc();
    if e.i != e.b.len() {
        return None;
    }
    if r.nu && r.px != 0.0 {
        return None; // nombre sans unité : invalide pour une longueur
    }
    Some(Lon::Val(r.px, r.pct))
}

fn nombre(v: &str) -> Option<f32> {
    v.trim().parse().ok()
}

// ---------------------------------------------------------------------------
// Couleurs
// ---------------------------------------------------------------------------

const NOMS: [(&str, u32); 74] = [
    ("black", 0x000000), ("white", 0xffffff), ("red", 0xff0000), ("green", 0x008000), ("blue", 0x0000ff), ("yellow", 0xffff00),
    ("orange", 0xffa500), ("purple", 0x800080), ("gray", 0x808080), ("grey", 0x808080), ("silver", 0xc0c0c0), ("maroon", 0x800000),
    ("olive", 0x808000), ("lime", 0x00ff00), ("aqua", 0x00ffff), ("cyan", 0x00ffff), ("teal", 0x008080), ("navy", 0x000080),
    ("fuchsia", 0xff00ff), ("magenta", 0xff00ff), ("whitesmoke", 0xf5f5f5), ("gainsboro", 0xdcdcdc), ("lightgray", 0xd3d3d3),
    ("lightgrey", 0xd3d3d3), ("darkgray", 0xa9a9a9), ("darkgrey", 0xa9a9a9), ("dimgray", 0x696969), ("dimgrey", 0x696969),
    ("crimson", 0xdc143c), ("darkred", 0x8b0000), ("darkblue", 0x00008b), ("darkgreen", 0x006400), ("royalblue", 0x4169e1),
    ("steelblue", 0x4682b4), ("dodgerblue", 0x1e90ff), ("skyblue", 0x87ceeb), ("tomato", 0xff6347), ("coral", 0xff7f50),
    ("gold", 0xffd700), ("goldenrod", 0xdaa520), ("beige", 0xf5f5dc), ("ivory", 0xfffff0), ("linen", 0xfaf0e6), ("pink", 0xffc0cb),
    ("hotpink", 0xff69b4), ("salmon", 0xfa8072), ("indigo", 0x4b0082), ("violet", 0xee82ee), ("orchid", 0xda70d6), ("tan", 0xd2b48c),
    ("brown", 0xa52a2a), ("chocolate", 0xd2691e), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa), ("aliceblue", 0xf0f8ff),
    ("ghostwhite", 0xf8f8ff), ("snow", 0xfffafa), ("azure", 0xf0ffff), ("lightyellow", 0xffffe0), ("lightblue", 0xadd8e6),
    ("lightgreen", 0x90ee90), ("darkorange", 0xff8c00), ("slategray", 0x708090), ("darkslategray", 0x2f4f4f),
    ("midnightblue", 0x191970), ("firebrick", 0xb22222), ("seagreen", 0x2e8b57), ("forestgreen", 0x228b22),
    ("rebeccapurple", 0x663399), ("lightcoral", 0xf08080), ("mintcream", 0xf5fffa), ("honeydew", 0xf0fff0),
    ("cornflowerblue", 0x6495ed), ("darkviolet", 0x9400d3),
];

fn composante(s: &str, max: f32) -> Option<f32> {
    let s = s.trim();
    if let Some(p) = s.strip_suffix('%') {
        Some(p.trim().parse::<f32>().ok()? * max / 100.0)
    } else {
        s.parse().ok()
    }
}

fn hsl(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let h = ((h % 360.0) + 360.0) % 360.0 / 360.0;
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let t = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (t(h + 1.0 / 3.0) * 255.0, t(h) * 255.0, t(h - 1.0 / 3.0) * 255.0)
}

/// Couleur → ARGB. `courante` = valeur de currentColor.
pub fn couleur(v: &str, courante: u32) -> Option<u32> {
    let v = v.trim();
    let low = v.to_ascii_lowercase();
    if let Some(h) = low.strip_prefix('#') {
        let x = u32::from_str_radix(h, 16).ok()?;
        let d = |n: u32| n * 17;
        return Some(match h.len() {
            3 => 0xFF00_0000 | d(x >> 8 & 15) << 16 | d(x >> 4 & 15) << 8 | d(x & 15),
            4 => d(x & 15) << 24 | d(x >> 12 & 15) << 16 | d(x >> 8 & 15) << 8 | d(x >> 4 & 15),
            6 => 0xFF00_0000 | x,
            8 => (x & 0xFF) << 24 | x >> 8,
            _ => return None,
        });
    }
    if low == "transparent" {
        return Some(0);
    }
    if low == "currentcolor" {
        return Some(courante);
    }
    if let Some(r) = low.strip_prefix("light-dark(") {
        // thème clair
        let r = r.strip_suffix(')').unwrap_or(r);
        let f = virgule(r);
        return couleur(&r[..f], courante);
    }
    if let Some(p) = low.find('(') {
        let nom = &low[..p];
        let inner = low[p + 1..].trim_end_matches(')');
        let parts: Vec<&str> = inner.split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace()).filter(|s| !s.is_empty()).collect();
        if parts.len() < 3 {
            return None;
        }
        let a = parts.get(3).and_then(|x| composante(x, 1.0)).unwrap_or(1.0).clamp(0.0, 1.0);
        let (r, g, b) = match nom {
            "rgb" | "rgba" => (composante(parts[0], 255.0)?, composante(parts[1], 255.0)?, composante(parts[2], 255.0)?),
            "hsl" | "hsla" => {
                let h: f32 = parts[0].trim_end_matches("deg").parse().ok()?;
                hsl(h, composante(parts[1], 1.0)?, composante(parts[2], 1.0)?)
            }
            _ => return None,
        };
        let c = |x: f32| (x.clamp(0.0, 255.0) + 0.5) as u32;
        return Some(c(a * 255.0) << 24 | c(r) << 16 | c(g) << 8 | c(b));
    }
    NOMS.iter().find(|(n, _)| *n == low).map(|(_, c)| 0xFF00_0000 | c)
}

/// Première virgule hors parenthèses.
fn virgule(s: &str) -> usize {
    let mut prof = 0;
    for (i, c) in s.bytes().enumerate() {
        match c {
            b'(' => prof += 1,
            b')' => prof -= 1,
            b',' if prof == 0 => return i,
            _ => {}
        }
    }
    s.len()
}

/// Mélange une couleur ARGB sur un fond opaque.
pub fn sur(fond: u32, c: u32) -> u32 {
    let a = c >> 24;
    if a >= 255 {
        return c | 0xFF00_0000;
    }
    0xFF00_0000 | ros_user::police::melange(fond & 0xFFFFFF, c & 0xFFFFFF, a)
}

/// Première couleur trouvée dans une valeur (fond « background », dégradés…).
fn premiere_couleur(v: &str, courante: u32) -> Option<u32> {
    for j in jetons(v) {
        if let Some(c) = couleur(j.trim_end_matches(','), courante) {
            return Some(c);
        }
        let low = j.to_ascii_lowercase();
        if low.contains("gradient(") {
            let inner = &j[j.find('(')? + 1..];
            for morceau in inner.split(',') {
                // « #fff 10% » → premier jeton
                if let Some(t) = jetons(morceau).first() {
                    if let Some(c) = couleur(t, courante) {
                        return Some(c);
                    }
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// var()
// ---------------------------------------------------------------------------

fn substituer(v: &str, vars: &[(String, String)], prof: u8) -> Option<String> {
    if !v.contains("var(") {
        return Some(String::from(v));
    }
    if prof > 10 {
        return None;
    }
    let mut out = String::new();
    let mut i = 0;
    let b = v.as_bytes();
    while let Some(p) = v[i..].find("var(") {
        out.push_str(&v[i..i + p]);
        let deb = i + p + 4;
        let mut prof_p = 1;
        let mut f = deb;
        while f < b.len() {
            match b[f] {
                b'(' => prof_p += 1,
                b')' => {
                    prof_p -= 1;
                    if prof_p == 0 {
                        break;
                    }
                }
                _ => {}
            }
            f += 1;
        }
        let dedans = &v[deb..f.min(v.len())];
        let (nom, repli) = match dedans.find(',') {
            Some(c) => (dedans[..c].trim(), Some(dedans[c + 1..].trim())),
            None => (dedans.trim(), None),
        };
        let val = vars.iter().rev().find(|(k, _)| k == nom).map(|(_, x)| x.as_str()).or(repli)?;
        out.push_str(&substituer(val, vars, prof + 1)?);
        i = (f + 1).min(v.len());
    }
    out.push_str(&v[i..]);
    Some(out)
}

// ---------------------------------------------------------------------------
// Application des déclarations
// ---------------------------------------------------------------------------

fn quatre(v: &str, em: f32, ctx: &Ctx) -> Option<[Lon; 4]> {
    let j = jetons(v);
    let l: Vec<Lon> = j.iter().map(|x| lon(x, em, ctx)).collect::<Option<Vec<_>>>()?;
    Some(match l.len() {
        1 => [l[0]; 4],
        2 => [l[0], l[1], l[0], l[1]],
        3 => [l[0], l[1], l[2], l[1]],
        4 => [l[0], l[1], l[2], l[3]],
        _ => return None,
    })
}

fn epaisseur(v: &str, em: f32, ctx: &Ctx) -> Option<f32> {
    match v {
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        _ => lon(v, em, ctx).and_then(|l| l.fixe()),
    }
}

const STYLES_BORD: [&str; 10] = ["none", "hidden", "solid", "dashed", "dotted", "double", "groove", "ridge", "inset", "outset"];

/// « 1px solid #ccc » → (épaisseur, style présent, couleur).
fn bordure(v: &str, s: &Style, ctx: &Ctx) -> (Option<f32>, Option<bool>, Option<Option<u32>>) {
    let (mut w, mut st, mut c) = (None, None, None);
    for j in jetons(v) {
        let low = j.to_ascii_lowercase();
        if STYLES_BORD.contains(&low.as_str()) {
            st = Some(low != "none" && low != "hidden");
        } else if let Some(x) = epaisseur(&low, s.taille, ctx) {
            w = Some(x);
        } else if low == "currentcolor" {
            c = Some(None);
        } else if let Some(x) = couleur(j, s.couleur) {
            c = Some(Some(x));
        }
    }
    (w, st, c)
}

fn cotes(prop: &str) -> &'static [usize] {
    if prop.ends_with("-top") || prop.ends_with("-block-start") {
        &[0]
    } else if prop.ends_with("-right") || prop.ends_with("-inline-end") {
        &[1]
    } else if prop.ends_with("-bottom") || prop.ends_with("-block-end") {
        &[2]
    } else if prop.ends_with("-left") || prop.ends_with("-inline-start") {
        &[3]
    } else if prop.ends_with("-inline") {
        &[3, 1]
    } else if prop.ends_with("-block") {
        &[0, 2]
    } else {
        &[0, 1, 2, 3]
    }
}

fn taille_police(v: &str, parent: f32, ctx: &Ctx) -> Option<f32> {
    Some(match v {
        "xx-small" => 9.0,
        "x-small" => 10.0,
        "small" => 13.0,
        "medium" => 16.0,
        "large" => 18.0,
        "x-large" => 24.0,
        "xx-large" => 32.0,
        "xxx-large" => 48.0,
        "smaller" => parent * 0.83,
        "larger" => parent * 1.2,
        _ => {
            let l = lon(v, parent, ctx)?;
            match l {
                Lon::Val(px, pct) => px + pct * parent / 100.0,
                _ => return None,
            }
        }
    })
}

fn poids(v: &str, parent: u16) -> Option<u16> {
    Some(match v {
        "normal" => 400,
        "bold" => 700,
        "bolder" => (parent + 300).min(900),
        "lighter" => parent.saturating_sub(300).max(100),
        _ => v.parse::<f32>().ok()? as u16,
    })
}

fn interligne(v: &str, taille: f32, ctx: &Ctx) -> Option<Interligne> {
    if v == "normal" {
        return Some(Interligne::Normal);
    }
    if let Some(n) = nombre(v) {
        return Some(Interligne::Facteur(n));
    }
    let l = lon(v, taille, ctx)?;
    Some(Interligne::Px(l.res(taille)))
}

fn affichage(v: &str) -> Option<Aff> {
    let premier = v.split_ascii_whitespace().next()?;
    let deux = v.split_ascii_whitespace().nth(1);
    Some(match (premier, deux) {
        ("none", _) => Aff::Aucun,
        ("block", Some("flex")) => Aff::Flex,
        ("block", Some("grid")) => Aff::Grille,
        ("inline", Some("flex")) => Aff::FlexEnLigne,
        ("inline", Some("flow-root")) => Aff::BlocEnLigne,
        ("block", _) | ("flow-root", _) | ("table-caption", _) | ("ruby", _) | ("-webkit-box", _) => Aff::Bloc,
        ("inline", _) | ("contents", _) | ("ruby-text", _) => Aff::EnLigne,
        ("inline-block", _) | ("inline-table", _) | ("-webkit-inline-box", _) => Aff::BlocEnLigne,
        ("flex", _) | ("-webkit-flex", _) => Aff::Flex,
        ("inline-flex", _) => Aff::FlexEnLigne,
        ("grid", _) => Aff::Grille,
        ("inline-grid", _) => Aff::GrilleEnLigne,
        ("list-item", _) => Aff::Liste,
        ("table", _) => Aff::Table,
        ("table-row", _) => Aff::Ligne,
        ("table-row-group", _) | ("table-header-group", _) | ("table-footer-group", _) => Aff::Groupe,
        ("table-cell", _) => Aff::Cellule,
        _ => return None,
    })
}

fn justification(v: &str) -> Option<u8> {
    Some(match v.split_ascii_whitespace().last()? {
        "flex-start" | "start" | "left" | "normal" | "stretch" | "self-start" => 0,
        "center" => 1,
        "flex-end" | "end" | "right" | "self-end" => 2,
        "space-between" => 3,
        "space-around" => 4,
        "space-evenly" => 5,
        _ => return None,
    })
}

fn alignement(v: &str) -> Option<u8> {
    Some(match v.split_ascii_whitespace().last()? {
        "stretch" | "normal" => 0,
        "flex-start" | "start" | "self-start" | "left" => 1,
        "center" => 2,
        "flex-end" | "end" | "self-end" | "right" => 3,
        "baseline" | "first" | "last" => 4,
        "auto" => 255,
        _ => return None,
    })
}

fn appliquer(s: &mut Style, p: &Style, prop: &str, v: &str, ctx: &Ctx) {
    let low = v.to_ascii_lowercase();
    let l = low.as_str();
    let em = s.taille;
    if matches!(l, "inherit" | "initial" | "unset" | "revert" | "revert-layer") {
        let herite = l == "inherit";
        match prop {
            "color" => s.couleur = if herite || l != "initial" { p.couleur } else { 0xFF00_0000 },
            "background" | "background-color" => {
                s.fond = if herite { p.fond } else { 0 };
                if !herite {
                    s.fond_img = None;
                } else {
                    s.fond_img = p.fond_img.clone();
                }
            }
            "background-image" => s.fond_img = if herite { p.fond_img.clone() } else { None },
            "font-size" => s.taille = p.taille,
            "font-weight" => s.poids = if herite || l != "initial" { p.poids } else { 400 },
            "text-align" => s.aligne = if herite || l != "initial" { p.aligne } else { 0 },
            _ => {}
        }
        return;
    }
    match prop {
        "display" => {
            if let Some(a) = affichage(l) {
                s.aff = a;
            }
        }
        "position" => {
            s.position = match l {
                "relative" | "sticky" => 1,
                "absolute" => 2,
                "fixed" => 3,
                _ => 0,
            };
            s.hors_flux = s.position >= 2;
        }
        "top" => s.inset[0] = lon(l, em, ctx).unwrap_or(Lon::Auto),
        "right" => s.inset[1] = lon(l, em, ctx).unwrap_or(Lon::Auto),
        "bottom" => s.inset[2] = lon(l, em, ctx).unwrap_or(Lon::Auto),
        "left" => s.inset[3] = lon(l, em, ctx).unwrap_or(Lon::Auto),
        "inset" => {
            if let Some(q) = quatre(l, em, ctx) {
                s.inset = q;
            }
        }
        "color" => {
            if let Some(c) = couleur(l, p.couleur) {
                s.couleur = c;
            }
        }
        "background-color" => {
            if let Some(c) = couleur(l, s.couleur) {
                s.fond = c;
            }
        }
        "background" | "background-image" => {
            if l == "none" {
                s.fond_img = None;
                if prop == "background" {
                    s.fond = 0;
                }
            } else {
                if let Some(u) = crate::images::url_css(v) {
                    s.fond_img = Some(u);
                } else if prop == "background-image" {
                    s.fond_img = None;
                }
                if let Some(c) = premiere_couleur(v, s.couleur) {
                    s.fond = c;
                } else if prop == "background" && s.fond_img.is_none() {
                    s.fond = 0;
                }
            }
        }
        "margin" | "margin-top" | "margin-right" | "margin-bottom" | "margin-left" | "margin-inline" | "margin-block"
        | "margin-inline-start" | "margin-inline-end" | "margin-block-start" | "margin-block-end" => {
            if prop == "margin" {
                if let Some(q) = quatre(l, em, ctx) {
                    s.marge = q;
                }
            } else if prop == "margin-inline" || prop == "margin-block" {
                let j = jetons(l);
                let a = j.first().and_then(|x| lon(x, em, ctx));
                let b = j.get(1).and_then(|x| lon(x, em, ctx)).or(a);
                let k = cotes(prop);
                if let (Some(a), Some(b)) = (a, b) {
                    s.marge[k[0]] = a;
                    s.marge[k[1]] = b;
                }
            } else if let Some(x) = lon(l, em, ctx) {
                for &k in cotes(prop) {
                    s.marge[k] = x;
                }
            }
        }
        "padding" | "padding-top" | "padding-right" | "padding-bottom" | "padding-left" | "padding-inline" | "padding-block"
        | "padding-inline-start" | "padding-inline-end" | "padding-block-start" | "padding-block-end" => {
            if prop == "padding" {
                if let Some(q) = quatre(l, em, ctx) {
                    s.remb = q;
                }
            } else if prop == "padding-inline" || prop == "padding-block" {
                let j = jetons(l);
                let a = j.first().and_then(|x| lon(x, em, ctx));
                let b = j.get(1).and_then(|x| lon(x, em, ctx)).or(a);
                let k = cotes(prop);
                if let (Some(a), Some(b)) = (a, b) {
                    s.remb[k[0]] = a;
                    s.remb[k[1]] = b;
                }
            } else if let Some(x) = lon(l, em, ctx) {
                for &k in cotes(prop) {
                    s.remb[k] = x;
                }
            }
        }
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left" | "border-inline" | "border-block"
        | "border-inline-start" | "border-inline-end" | "border-block-start" | "border-block-end" => {
            let (w, st, c) = bordure(v, s, ctx);
            for &k in cotes(prop) {
                s.bord[k] = w.unwrap_or(3.0);
                s.bord_s[k] = st.unwrap_or(false);
                s.bord_c[k] = c.unwrap_or(None);
            }
        }
        "border-width" => {
            let j = jetons(l);
            let w: Vec<f32> = j.iter().filter_map(|x| epaisseur(x, em, ctx)).collect();
            let q = match w.len() {
                1 => [w[0]; 4],
                2 => [w[0], w[1], w[0], w[1]],
                3 => [w[0], w[1], w[2], w[1]],
                4 => [w[0], w[1], w[2], w[3]],
                _ => return,
            };
            s.bord = q;
        }
        "border-style" => {
            let j = jetons(l);
            let w: Vec<bool> = j.iter().map(|x| *x != "none" && *x != "hidden").collect();
            let q = match w.len() {
                1 => [w[0]; 4],
                2 => [w[0], w[1], w[0], w[1]],
                3 => [w[0], w[1], w[2], w[1]],
                4 => [w[0], w[1], w[2], w[3]],
                _ => return,
            };
            s.bord_s = q;
        }
        "border-color" => {
            let j = jetons(v);
            let w: Vec<Option<u32>> = j.iter().map(|x| couleur(x, s.couleur)).collect();
            if w.iter().any(|x| x.is_none()) {
                return;
            }
            let q = match w.len() {
                1 => [w[0]; 4],
                2 => [w[0], w[1], w[0], w[1]],
                3 => [w[0], w[1], w[2], w[1]],
                4 => [w[0], w[1], w[2], w[3]],
                _ => return,
            };
            s.bord_c = q;
        }
        _ if prop.starts_with("border-") && (prop.ends_with("-width") || prop.ends_with("-style") || prop.ends_with("-color")) && !prop.contains("radius") => {
            let base = &prop[..prop.rfind('-').unwrap()];
            let k = cotes(base);
            for &k in k {
                if prop.ends_with("-width") {
                    if let Some(x) = epaisseur(l, em, ctx) {
                        s.bord[k] = x;
                    }
                } else if prop.ends_with("-style") {
                    s.bord_s[k] = l != "none" && l != "hidden";
                } else if let Some(c) = couleur(l, s.couleur) {
                    s.bord_c[k] = Some(c);
                }
            }
        }
        "border-radius" => {
            if let Some(x) = jetons(l).first().and_then(|x| lon(x.split('/').next().unwrap_or(""), em, ctx)) {
                s.rayon = x;
            }
        }
        "width" => {
            if let Some(x) = lon(l, em, ctx) {
                s.l = x;
            }
        }
        "height" => {
            if let Some(x) = lon(l, em, ctx) {
                s.h = x;
            }
        }
        "max-width" => {
            if let Some(x) = lon(l, em, ctx) {
                s.l_max = x;
            }
        }
        "min-width" => {
            if let Some(x) = lon(l, em, ctx) {
                s.l_min = x;
            }
        }
        "min-height" => {
            if let Some(x) = lon(l, em, ctx) {
                s.h_min = x;
            }
        }
        "box-sizing" => s.boite_bord = l == "border-box",
        "font-size" => {
            if let Some(t) = taille_police(l, p.taille, ctx) {
                s.taille = t.clamp(4.0, 200.0);
            }
        }
        "font-weight" => {
            if let Some(w) = poids(l, p.poids) {
                s.poids = w;
            }
        }
        "font-family" => {
            s.mono = l.contains("mono") || l.contains("courier") || l.contains("consolas") || l.contains("menlo");
        }
        "font" => {
            // [style] [variant] [poids] taille[/interligne] famille
            let j = jetons(l);
            let Some(k) = j.iter().position(|x| x.starts_with(|c: char| c.is_ascii_digit() || c == '.') && !x.chars().all(|c| c.is_ascii_digit())) else { return };
            for x in &j[..k] {
                if let Some(w) = poids(x, p.poids) {
                    s.poids = w;
                }
            }
            let (t, li) = match j[k].split_once('/') {
                Some((a, b)) => (a, Some(b)),
                None => (j[k], None),
            };
            if let Some(t) = taille_police(t, p.taille, ctx) {
                s.taille = t;
            }
            s.interligne = li.and_then(|x| interligne(x, s.taille, ctx)).unwrap_or(Interligne::Normal);
            let fam = j[k + 1..].join(" ");
            s.mono = fam.contains("mono") || fam.contains("courier");
        }
        "line-height" => {
            if let Some(x) = interligne(l, em, ctx) {
                s.interligne = x;
            }
        }
        "text-align" => {
            s.aligne = match l {
                "center" | "-webkit-center" | "-moz-center" => 1,
                "right" | "end" | "-webkit-right" => 2,
                _ => 0,
            }
        }
        "text-transform" => {
            s.casse = match l {
                "uppercase" => 1,
                "lowercase" => 2,
                "capitalize" => 3,
                _ => 0,
            }
        }
        "text-decoration" | "text-decoration-line" => {
            s.souligne = l.contains("underline");
            s.barre = l.contains("line-through");
        }
        "white-space" | "white-space-collapse" => {
            s.blanc = match l {
                "nowrap" => 1,
                "pre" => 2,
                "pre-wrap" | "pre-line" | "break-spaces" | "preserve" => 3,
                _ => 0,
            }
        }
        "text-wrap" | "text-wrap-mode" if l == "nowrap" => s.blanc = 1,
        "visibility" => s.visible = l == "visible",
        "opacity" => {
            if nombre(l).is_some_and(|o| o < 0.05) {
                s.visible = false;
            }
        }
        "list-style" | "list-style-type" => {
            for j in jetons(l) {
                s.puce = match j {
                    "none" => 0,
                    "disc" => 1,
                    "circle" => 2,
                    "square" => 3,
                    "decimal" | "decimal-leading-zero" | "lower-roman" | "upper-roman" => 4,
                    "lower-alpha" | "lower-latin" => 5,
                    "upper-alpha" | "upper-latin" => 6,
                    _ => continue,
                };
            }
        }
        "flex-direction" => s.colonne = l.starts_with("column"),
        "flex-wrap" => s.enrouler = l.starts_with("wrap"),
        "flex-flow" => {
            for j in jetons(l) {
                match j {
                    "row" | "row-reverse" => s.colonne = false,
                    "column" | "column-reverse" => s.colonne = true,
                    "wrap" | "wrap-reverse" => s.enrouler = true,
                    "nowrap" => s.enrouler = false,
                    _ => {}
                }
            }
        }
        "justify-content" => {
            if let Some(x) = justification(l) {
                s.justifier = x;
            }
        }
        "align-items" => {
            if let Some(x) = alignement(l) {
                s.aligner = if x == 255 { 0 } else { x };
            }
        }
        "place-items" => {
            if let Some(x) = jetons(l).first().and_then(|x| alignement(x)) {
                s.aligner = if x == 255 { 0 } else { x };
            }
        }
        "place-content" => {
            if let Some(x) = jetons(l).last().and_then(|x| justification(x)) {
                s.justifier = x;
            }
        }
        "align-self" => {
            if let Some(x) = alignement(l) {
                s.aligner_soi = x;
            }
        }
        "gap" | "grid-gap" => {
            let j = jetons(l);
            if let Some(a) = j.first().and_then(|x| lon(x, em, ctx)) {
                let b = j.get(1).and_then(|x| lon(x, em, ctx)).unwrap_or(a);
                s.ecart = (a, b);
            }
        }
        "row-gap" | "grid-row-gap" => {
            if let Some(a) = lon(l, em, ctx) {
                s.ecart.0 = a;
            }
        }
        "column-gap" | "grid-column-gap" => {
            if let Some(a) = lon(l, em, ctx) {
                s.ecart.1 = a;
            }
        }
        "flex" => {
            let j = jetons(l);
            match l {
                "none" => {
                    s.croissance = 0.0;
                    s.retrait = 0.0;
                    s.base_flex = Lon::Auto;
                }
                "auto" => {
                    s.croissance = 1.0;
                    s.retrait = 1.0;
                    s.base_flex = Lon::Auto;
                }
                _ => {
                    let mut nums = Vec::new();
                    let mut base = None;
                    for x in &j {
                        if let Some(n) = nombre(x) {
                            nums.push(n);
                        } else if let Some(b) = lon(x, em, ctx) {
                            base = Some(b);
                        }
                    }
                    if let Some(&g) = nums.first() {
                        s.croissance = g;
                        s.retrait = nums.get(1).copied().unwrap_or(1.0);
                        s.base_flex = base.unwrap_or(Lon::ZERO);
                    } else if let Some(b) = base {
                        s.croissance = 1.0;
                        s.retrait = 1.0;
                        s.base_flex = b;
                    }
                }
            }
        }
        "flex-grow" => {
            if let Some(n) = nombre(l) {
                s.croissance = n;
            }
        }
        "flex-shrink" => {
            if let Some(n) = nombre(l) {
                s.retrait = n;
            }
        }
        "flex-basis" => {
            if let Some(b) = lon(l, em, ctx) {
                s.base_flex = b;
            }
        }
        "grid-template-columns" => {
            s.colonnes = if l == "none" { None } else { Some(Rc::from(l)) };
        }
        "grid-column" | "grid-area" => {
            let partie = if prop == "grid-area" { l.split('/').nth(1).unwrap_or("") } else { l };
            let morceaux: Vec<&str> = partie.split('/').map(|x| x.trim()).collect();
            s.travee = 0;
            for m in &morceaux {
                if let Some(n) = m.strip_prefix("span") {
                    if let Some(n) = nombre(n) {
                        s.travee = n as u16;
                    }
                }
            }
            if morceaux.len() == 2 {
                if let (Some(a), Some(b)) = (nombre(morceaux[0]), nombre(morceaux[1])) {
                    if b < 0.0 {
                        s.travee = u16::MAX;
                    } else if b > a {
                        s.travee = (b - a) as u16;
                    }
                }
            }
        }
        "border-collapse" => s.fusion = l == "collapse",
        _ => {}
    }
}

fn decl(p: &str, v: String) -> Decl {
    Decl { prop: String::from(p), val: v, imp: false }
}

/// Attributs HTML de présentation, traduits en déclarations (priorité minimale).
fn presentation(d: &Dom, n: usize) -> Vec<Decl> {
    let nd = &d.n[n];
    let mut v = Vec::new();
    if nd.attrs.is_empty() {
        return v;
    }
    let b = nd.balise.as_str();
    let dim = |x: &str| -> String {
        let x = x.trim();
        if x.ends_with('%') { String::from(x) } else { alloc::format!("{}px", x.trim_end_matches("px")) }
    };
    if let Some(c) = nd.attr("bgcolor") {
        v.push(decl("background-color", String::from(c)));
    }
    if b == "font" {
        if let Some(c) = nd.attr("color") {
            v.push(decl("color", String::from(c)));
        }
    }
    if let Some(a) = nd.attr("align") {
        let a = a.to_ascii_lowercase();
        if b == "table" || b == "img" {
            if a == "center" {
                v.push(decl("margin-left", String::from("auto")));
                v.push(decl("margin-right", String::from("auto")));
            }
        } else if matches!(a.as_str(), "left" | "right" | "center" | "justify") {
            v.push(decl("text-align", a));
        }
    }
    if matches!(b, "table" | "td" | "th" | "col" | "hr" | "iframe" | "img" | "video" | "canvas") {
        if let Some(w) = nd.attr("width") {
            v.push(decl("width", dim(w)));
        }
        if matches!(b, "td" | "th" | "img" | "video" | "canvas") {
            if let Some(h) = nd.attr("height") {
                v.push(decl("height", dim(h)));
            }
        }
    }
    if b == "table" {
        if let Some(bo) = nd.attr("border").and_then(|x| x.trim().parse::<u32>().ok()).filter(|&x| x > 0) {
            v.push(decl("border", alloc::format!("{}px solid #808080", bo)));
        }
        if nd.attr("cellspacing").and_then(|x| x.trim().parse::<u32>().ok()) == Some(0) {
            v.push(decl("border-collapse", String::from("collapse")));
        }
    }
    if b == "td" || b == "th" {
        // cellpadding / border de la table englobante
        let mut p = nd.parent;
        for _ in 0..3 {
            if d.n[p].balise == "table" {
                if let Some(cp) = d.n[p].attr("cellpadding") {
                    v.push(decl("padding", dim(cp)));
                }
                if d.n[p].attr("border").and_then(|x| x.trim().parse::<u32>().ok()).is_some_and(|x| x > 0) {
                    v.push(decl("border", String::from("1px solid #808080")));
                }
                break;
            }
            p = d.n[p].parent;
        }
        if nd.attr("nowrap").is_some() {
            v.push(decl("white-space", String::from("nowrap")));
        }
    }
    v
}

/// Calcule le style de chaque nœud.
pub fn cascade(d: &Dom, regles: &[Regle], nb_ua: usize, idx: &Index, ctx: &mut Ctx) -> Vec<Style> {
    let mut st: Vec<Style> = Vec::with_capacity(d.n.len());
    st.push(Style::defaut());
    let mut cand = Vec::new();
    let mut m: Vec<(u8, u32, u32, u32, usize)> = Vec::new();
    for n in 1..d.n.len() {
        let nd = &d.n[n];
        let p = nd.parent;
        if nd.est_texte() {
            let s = st[p].clone();
            st.push(s);
            continue;
        }
        let mut s = Style::herite(&st[p]);
        idx.candidats(d, n, &mut cand);
        m.clear();
        for &(ri, si) in &cand {
            let r = &regles[ri as usize];
            let sel = &r.sels[si as usize];
            if !css::correspond(d, sel, n) {
                continue;
            }
            let ua = (ri as usize) < nb_ua;
            for (di, dc) in r.decls.iter().enumerate() {
                let niv = match (ua, dc.imp) {
                    (true, false) => 0,
                    (false, false) => 1,
                    (false, true) => 3,
                    (true, true) => 5,
                };
                m.push((niv, sel.spec, ri, di as u32, usize::MAX));
            }
        }
        // attributs de présentation (bgcolor, align, width…) puis style=""
        let mut inline: Vec<Decl> = presentation(d, n);
        let np = inline.len();
        for (di, dc) in inline.iter().enumerate() {
            m.push((1, 0, 0, di as u32, di));
            let _ = dc;
        }
        if let Some(x) = nd.attr("style") {
            inline.extend(css::declarations(x.as_bytes()));
        }
        for (di, dc) in inline.iter().enumerate().skip(np) {
            m.push((if dc.imp { 4 } else { 2 }, u32::MAX, 0, di as u32, di));
        }
        m.sort_unstable_by_key(|x| (x.0, x.1, x.2, x.3));
        let decl = |e: &(u8, u32, u32, u32, usize)| -> &Decl {
            if e.4 != usize::MAX { &inline[e.4] } else { &regles[e.2 as usize].decls[e.3 as usize] }
        };
        // 1. variables
        for e in &m {
            let dc = decl(e);
            if dc.prop.starts_with("--") {
                let v = Rc::make_mut(&mut s.vars);
                if let Some(x) = v.iter_mut().find(|(k, _)| *k == dc.prop) {
                    x.1 = dc.val.clone();
                } else {
                    v.push((dc.prop.clone(), dc.val.clone()));
                }
            }
        }
        // 2. taille de police (les em des autres propriétés en dépendent), 3. le reste
        for passe in 0..2 {
            for e in &m {
                let dc = decl(e);
                if dc.prop.starts_with("--") {
                    continue;
                }
                let police = dc.prop == "font-size" || dc.prop == "font";
                if police != (passe == 0) {
                    continue;
                }
                let Some(val) = substituer(&dc.val, &s.vars, 0) else { continue };
                let parent = &st[p];
                appliquer(&mut s, parent, &dc.prop, &val, ctx);
            }
        }
        // bords « currentColor », couleur derrière l'élément
        for k in 0..4 {
            if s.bord_c[k].is_none() {
                s.bord_c[k] = Some(s.couleur);
            }
        }
        if s.fond >> 24 != 0 {
            s.derriere = sur(st[p].derriere, s.fond);
        }
        if nd.balise == "html" {
            ctx.rem = s.taille;
        }
        st.push(s);
    }
    st
}
