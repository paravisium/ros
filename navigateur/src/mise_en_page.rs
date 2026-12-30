//! Mise en page : boîtes bloc (marges, bords, centrage), texte en ligne
//! (retour à la ligne, alignement), flex, grille, tableaux, listes,
//! contrôles de formulaire. Produit une liste d'ordres de dessin en
//! coordonnées du document ; le défilement ne fait que la rejouer.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use ros_user::police::*;

use crate::dom::Dom;
use crate::images::{Catalogue, Image};
use alloc::sync::Arc;
use crate::maths::Arrondi;
use crate::style::{jetons, lon, sur, Aff, Ctx, Style};

#[derive(Clone)]
pub enum Cmd {
    Rien,
    Rect { x: i32, y: i32, w: i32, h: i32, c: u32, r: i16 },
    Texte { x: i32, y: i32, deb: u32, fin: u32, c: u32, p: u8 },
    Zone { x: i32, y: i32, w: i32, h: i32, lien: u32 },
    Image { x: i32, y: i32, w: i32, h: i32, id: u16, cx: i32, cy: i32, cw: i32, ch: i32 },
}

impl Cmd {
    fn decaler(&mut self, dx: i32, dy: i32) {
        match self {
            Cmd::Rect { x, y, .. } | Cmd::Texte { x, y, .. } | Cmd::Zone { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Cmd::Image { x, y, cx, cy, .. } => {
                *x += dx;
                *y += dy;
                *cx += dx;
                *cy += dy;
            }
            Cmd::Rien => {}
        }
    }
}

pub struct Rendu {
    pub cmds: Vec<Cmd>,
    pub texte: String,
    pub liens: Vec<String>,
    pub hauteur: i32,
    pub fond: u32,
    pub images: Vec<Arc<Image>>,
}

impl Rendu {
    pub fn vide() -> Self {
        Rendu { cmds: Vec::new(), texte: String::new(), liens: Vec::new(), hauteur: 0, fond: 0xFFFF_FFFF, images: Vec::new() }
    }
}

/// Images déjà décodées, indexées par nœud DOM.
pub struct Visuels<'a> {
    pub cat: &'a Catalogue,
    pub img: &'a [Option<u16>],
    pub fond: &'a [Option<u16>],
}

impl Visuels<'_> {
    pub fn vide() -> Visuels<'static> {
        Visuels { cat: &CATALOGUE_VIDE, img: &[], fond: &[] }
    }
}

static CATALOGUE_VIDE: Catalogue = Catalogue { par_url: Vec::new() };

pub static POLICES: [&Police; 16] = [&PETIT, &R13, &UI, &R18, &R22, &R28, &R36, &B13, &UI_GRAS, &B18, &TITRE, &B28, &B36, &B48, &MONO13, &MONO];

/// Atlas le plus proche de la taille et de la graisse demandées.
pub fn police(s: &Style) -> u8 {
    let t = s.taille;
    let table: &[(f32, u8)] = if s.mono {
        &[(13.0, 14), (15.0, 15)]
    } else if s.poids >= 600 {
        &[(13.0, 7), (15.0, 8), (18.0, 9), (22.0, 10), (28.0, 11), (36.0, 12), (48.0, 13)]
    } else {
        &[(12.5, 0), (13.5, 1), (15.0, 2), (18.0, 3), (22.0, 4), (28.0, 5), (36.0, 6)]
    };
    let mut best = table[0].1;
    let mut ecart = f32::MAX;
    for &(x, i) in table {
        let e = (t / x).max(x / t);
        if e < ecart {
            ecart = e;
            best = i;
        }
    }
    best
}

fn metriques(s: &Style) -> (f32, f32) {
    let p = POLICES[police(s) as usize];
    let a = p.montee as f32;
    let d = (p.hauteur_ligne - p.montee) as f32;
    let demi = (s.hauteur_ligne() - (a + d)) / 2.0;
    (a + demi, d + demi)
}

fn transformer(t: &str, casse: u8) -> Cow<'_, str> {
    match casse {
        1 => Cow::Owned(t.to_uppercase()),
        2 => Cow::Owned(t.to_lowercase()),
        3 => {
            let mut o = String::with_capacity(t.len());
            let mut debut = true;
            for c in t.chars() {
                if debut && c.is_alphabetic() {
                    o.extend(c.to_uppercase());
                } else {
                    o.push(c);
                }
                debut = c.is_whitespace();
            }
            Cow::Owned(o)
        }
        _ => Cow::Borrowed(t),
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Remplir,
    Ajuster,
    Fixe(f32),
}

#[derive(Clone, Copy, Default)]
struct Geo {
    m: [f32; 4],
    b: [f32; 4],
    p: [f32; 4],
    w: f32,
}

impl Geo {
    fn horiz(&self) -> f32 {
        self.b[1] + self.b[3] + self.p[1] + self.p[3]
    }
    fn vert(&self) -> f32 {
        self.b[0] + self.b[2] + self.p[0] + self.p[2]
    }
    fn bw(&self) -> f32 {
        self.w + self.horiz()
    }
    fn ow(&self) -> f32 {
        self.bw() + self.m[1] + self.m[3]
    }
}

enum Genre {
    Mot { deb: u32, fin: u32, c: u32, p: u8, sl: bool, br: bool, lien: u32 },
    Boite(Vec<Cmd>),
}

struct Item {
    x: f32,
    w: f32,
    asc: f32,
    desc: f32,
    k: Genre,
}

/// Contexte de mise en ligne : la ligne en cours et la position verticale.
struct Lignes {
    x0: f32,
    y: f32,
    w: f32,
    aligne: u8,
    items: Vec<Item>,
    cx: f32,
    espace: bool,
    strut: (f32, f32),
    base: Option<f32>,
}

impl Lignes {
    fn vider(&mut self, out: &mut Vec<Cmd>, force: bool) {
        if self.items.is_empty() && !force {
            self.espace = false;
            self.cx = 0.0;
            return;
        }
        let (mut a, mut d) = self.strut;
        for it in &self.items {
            a = a.max(it.asc);
            d = d.max(it.desc);
        }
        let off = match self.aligne {
            1 => ((self.w - self.cx) / 2.0).max(0.0),
            2 => (self.w - self.cx).max(0.0),
            _ => 0.0,
        };
        let base = self.y + a;
        let bi = base.round() as i32;
        for it in self.items.drain(..) {
            let x = self.x0 + off + it.x;
            let xi = x.round() as i32;
            let wi = it.w.round() as i32;
            match it.k {
                Genre::Mot { deb, fin, c, p, sl, br, lien } => {
                    if c != 0 {
                        out.push(Cmd::Texte { x: xi, y: bi, deb, fin, c, p });
                        if sl {
                            out.push(Cmd::Rect { x: xi, y: bi + 2, w: wi, h: 1, c, r: 0 });
                        }
                        if br {
                            out.push(Cmd::Rect { x: xi, y: bi - (it.asc * 0.3) as i32, w: wi, h: 1, c, r: 0 });
                        }
                    }
                    if lien != 0 {
                        out.push(Cmd::Zone { x: xi - 3, y: self.y as i32, w: wi + 6, h: (a + d) as i32, lien });
                    }
                }
                Genre::Boite(cmds) => {
                    let top = (base - it.asc).round() as i32;
                    for mut c in cmds {
                        c.decaler(xi, top);
                        out.push(c);
                    }
                }
            }
        }
        if self.base.is_none() {
            self.base = Some(base);
        }
        self.y += a + d;
        self.cx = 0.0;
        self.espace = false;
    }
}

/// Style d'un texte en cours de mise en ligne.
#[derive(Clone, Copy)]
struct Ts {
    pi: u8,
    c: u32,
    asc: f32,
    desc: f32,
    esp: f32,
    lien: u32,
    sl: bool,
    br: bool,
    nowrap: bool,
}

struct Moteur<'a> {
    d: &'a Dom,
    s: &'a [Style],
    ctx: &'a Ctx,
    vis: Visuels<'a>,
    images: Vec<Arc<Image>>,
    texte: String,
    liens: Vec<String>,
    cache: Vec<Option<(f32, f32)>>,
    lien: u32,
    sans_fond: [usize; 2],
}

impl Moteur<'_> {
    fn image_de(&self, n: usize, fond: bool) -> Option<Arc<Image>> {
        let ids = if fond { self.vis.fond } else { self.vis.img };
        let id = *ids.get(n)?.as_ref()?;
        self.vis.cat.par_url.get(id as usize).and_then(|(_, i)| i.clone())
    }

    fn pousser_image(&mut self, img: &Arc<Image>) -> u16 {
        if let Some(i) = self.images.iter().position(|x| Arc::ptr_eq(x, img)) {
            return i as u16;
        }
        self.images.push(img.clone());
        (self.images.len() - 1) as u16
    }
}

fn attr_px(v: Option<&str>) -> Option<f32> {
    let v = v?.trim().trim_end_matches("px");
    v.parse::<f32>().ok().filter(|x| *x >= 0.0)
}

impl<'a> Moteur<'a> {
    fn aff(&self, n: usize) -> Aff {
        let nd = &self.d.n[n];
        if nd.est_texte() {
            return Aff::EnLigne;
        }
        let s = &self.s[n];
        if s.hors_flux { Aff::Aucun } else { s.aff }
    }

    fn est_bloc(&self, n: usize) -> bool {
        matches!(self.aff(n), Aff::Bloc | Aff::Flex | Aff::Grille | Aff::Liste | Aff::Table | Aff::Ligne | Aff::Groupe | Aff::Cellule)
    }

    fn remplace(&self, n: usize) -> bool {
        matches!(
            self.d.n[n].balise.as_str(),
            "img" | "input" | "select" | "textarea" | "svg" | "iframe" | "video" | "canvas" | "embed" | "object" | "audio" | "progress" | "meter"
        )
    }

    fn a_decor(&self, n: usize) -> bool {
        let s = &self.s[n];
        s.fond >> 24 != 0 || (0..4).any(|k| s.bord_eff(k) > 0.0)
    }

    fn atomique(&self, n: usize) -> bool {
        if self.d.n[n].est_texte() {
            return false;
        }
        match self.aff(n) {
            Aff::BlocEnLigne | Aff::FlexEnLigne | Aff::GrilleEnLigne => true,
            Aff::EnLigne => self.remplace(n) || self.a_decor(n) || self.s[n].remb.iter().any(|l| l.res(0.0) > 0.0),
            _ => false,
        }
    }

    fn texte_vide(&self, n: usize) -> bool {
        let nd = &self.d.n[n];
        nd.est_texte() && self.s[n].blanc < 2 && nd.texte.bytes().all(|b| b.is_ascii_whitespace())
    }

    fn enfants_utiles(&self, n: usize) -> Vec<usize> {
        self.d.n[n].enfants.iter().copied().filter(|&c| self.aff(c) != Aff::Aucun && !self.texte_vide(c)).collect()
    }

    fn nouveau_lien(&mut self, n: usize) -> bool {
        let nd = &self.d.n[n];
        // élément écouté par JavaScript : les clics vont au moteur JS
        if let Some(k) = nd.attr("data-ros-js").and_then(|x| x.parse::<u32>().ok()) {
            self.lien = 0x8000_0000 | k;
            return true;
        }
        if nd.balise == "a" {
            if let Some(h) = nd.attr("href") {
                self.liens.push(String::from(h));
                self.lien = self.liens.len() as u32;
                return true;
            }
        }
        false
    }

    // -----------------------------------------------------------------------
    // Largeurs
    // -----------------------------------------------------------------------

    fn largeur_explicite(&self, n: usize, cb: f32) -> Option<f32> {
        let s = &self.s[n];
        if s.l.est_val() {
            let h = s.bord_eff(1) + s.bord_eff(3) + s.remb[1].res(cb) + s.remb[3].res(cb);
            let w = s.l.res(cb);
            return Some(if s.boite_bord { (w - h).max(0.0) } else { w.max(0.0) });
        }
        if matches!(self.d.n[n].balise.as_str(), "img" | "svg" | "iframe" | "video" | "canvas" | "embed" | "object") {
            return attr_px(self.d.n[n].attr("width"));
        }
        None
    }

    fn borner(&self, n: usize, w: f32, cb: f32, horiz: f32) -> f32 {
        let s = &self.s[n];
        let adj = if s.boite_bord { horiz } else { 0.0 };
        let mut w = w;
        if s.l_max.est_val() {
            w = w.min(s.l_max.res(cb) - adj);
        }
        if s.l_min.est_val() {
            w = w.max(s.l_min.res(cb) - adj);
        }
        w
    }

    fn geo(&mut self, n: usize, cb: f32, mode: Mode) -> Geo {
        let st = self.s;
        let s = &st[n];
        let mut g = Geo::default();
        for k in 0..4 {
            g.m[k] = s.marge[k].res(cb);
            g.b[k] = s.bord_eff(k);
            g.p[k] = s.remb[k].res(cb).max(0.0);
        }
        let horiz = g.horiz();
        g.w = match mode {
            Mode::Fixe(bw) => (bw - horiz).max(0.0),
            _ => {
                let w = if let Some(w) = self.largeur_explicite(n, cb) {
                    w
                } else if matches!(mode, Mode::Remplir) && s.aff != Aff::Table && !self.remplace(n) {
                    cb - g.m[1] - g.m[3] - horiz
                } else {
                    let (mn, mx) = self.intr_contenu(n);
                    let dispo = cb - g.m[1] - g.m[3] - horiz;
                    mx.min(dispo).max(mn)
                };
                self.borner(n, w, cb, horiz)
            }
        };
        g.w = g.w.max(0.0);
        if matches!(mode, Mode::Remplir) {
            let reste = cb - g.ow();
            if reste > 0.0 {
                let (ga, da) = (s.marge[3].auto(), s.marge[1].auto());
                if ga && da {
                    g.m[3] += reste / 2.0;
                    g.m[1] += reste / 2.0;
                } else if ga {
                    g.m[3] += reste;
                }
            }
        }
        g
    }

    /// Taille naturelle des éléments remplacés (images, champs…).
    fn taille_remplace(&self, n: usize) -> (f32, f32) {
        let nd = &self.d.n[n];
        let s = &self.s[n];
        let lh = s.hauteur_ligne();
        let p = POLICES[police(s) as usize];
        let aw = attr_px(nd.attr("width"));
        let ah = attr_px(nd.attr("height"));
        match nd.balise.as_str() {
            "img" | "svg" | "video" | "canvas" | "iframe" | "embed" | "object" => {
                if nd.balise == "img" {
                    if let Some(im) = self.image_de(n, false) {
                        let (nw, nh) = (im.w as f32, im.h.max(1) as f32);
                        return match (aw, ah) {
                            (Some(w), Some(h)) => (w, h),
                            (Some(w), None) => (w, w * nh / nw.max(1.0)),
                            (None, Some(h)) => (h * nw / nh, h),
                            (None, None) => (nw, nh),
                        };
                    }
                }
                let (dw, dh) = if matches!(nd.balise.as_str(), "img" | "svg") { (0.0, 0.0) } else { (300.0, 150.0) };
                match (aw, ah) {
                    (Some(w), Some(h)) => (w, h),
                    (Some(w), None) => (w, if dw > 0.0 { w / 2.0 } else { w * 0.66 }),
                    (None, Some(h)) => (h * 1.5, h),
                    (None, None) => {
                        let alt = nd.attr("alt").unwrap_or("").trim();
                        if nd.balise == "img" && !alt.is_empty() {
                            (p.largeur(alt) as f32, lh)
                        } else {
                            (dw, dh)
                        }
                    }
                }
            }
            "input" => {
                let t = nd.attr("type").unwrap_or("text").to_ascii_lowercase();
                match t.as_str() {
                    "checkbox" | "radio" => (13.0, 13.0),
                    "submit" | "button" | "reset" => (p.largeur(self.libelle_bouton(n)) as f32, lh),
                    "range" => (130.0, 16.0),
                    "color" => (40.0, 20.0),
                    _ => {
                        let taille = nd.attr("size").and_then(|x| x.parse::<f32>().ok()).unwrap_or(20.0);
                        (taille * s.taille * 0.5, lh)
                    }
                }
            }
            "textarea" => {
                let cols = nd.attr("cols").and_then(|x| x.parse::<f32>().ok()).unwrap_or(30.0);
                let rows = nd.attr("rows").and_then(|x| x.parse::<f32>().ok()).unwrap_or(3.0);
                (cols * s.taille * 0.5, rows * lh)
            }
            "select" => (p.largeur(&self.texte_select(n)) as f32 + 6.0, lh),
            "audio" => (300.0, 40.0),
            _ => (160.0, 12.0),
        }
    }

    fn libelle_bouton(&self, n: usize) -> &str {
        let nd = &self.d.n[n];
        nd.attr("value").unwrap_or(match nd.attr("type").unwrap_or("") {
            "reset" => "Réinitialiser",
            "submit" => "Envoyer",
            _ => "",
        })
    }

    fn texte_select(&self, n: usize) -> String {
        let d = self.d;
        let mut choix = None;
        let mut pile = vec![n];
        while let Some(x) = pile.pop() {
            for &c in d.n[x].enfants.iter().rev() {
                pile.push(c);
            }
            if d.n[x].balise == "option" && (choix.is_none() || d.n[x].attr("selected").is_some()) {
                let t: String = d.n[x].enfants.iter().filter(|&&c| d.n[c].est_texte()).map(|&c| d.n[c].texte.trim()).collect();
                let sel = d.n[x].attr("selected").is_some();
                choix = Some(t);
                if sel {
                    break;
                }
            }
        }
        let mut t = choix.unwrap_or_default();
        t.push_str("  ▾");
        t
    }

    // -----------------------------------------------------------------------
    // Tailles intrinsèques (min-content, max-content), boîte de marge
    // -----------------------------------------------------------------------

    fn intr(&mut self, n: usize) -> (f32, f32) {
        if let Some(v) = self.cache[n] {
            return v;
        }
        let v = self.calc_intr(n);
        self.cache[n] = Some(v);
        v
    }

    fn calc_intr(&mut self, n: usize) -> (f32, f32) {
        let d = self.d;
        let st = self.s;
        let nd = &d.n[n];
        let s = &st[n];
        if nd.est_texte() {
            let p = POLICES[police(s) as usize];
            let t = transformer(&nd.texte, s.casse);
            if s.blanc == 2 {
                let w = t.split('\n').map(|l| p.largeur(l)).max().unwrap_or(0) as f32;
                return (w, w);
            }
            let esp = p.largeur(" ") as f32;
            let (mut mn, mut mx) = (0f32, 0f32);
            let mut k = 0;
            for m in t.split(|c: char| c.is_ascii_whitespace()) {
                if m.is_empty() {
                    continue;
                }
                let w = p.largeur(m) as f32;
                mn = mn.max(w);
                mx += w + if k > 0 { esp } else { 0.0 };
                k += 1;
            }
            if t.starts_with(|c: char| c.is_ascii_whitespace()) {
                mx += esp;
            }
            if t.ends_with(|c: char| c.is_ascii_whitespace()) && k > 0 {
                mx += esp;
            }
            if s.blanc == 1 {
                mn = mx;
            }
            return (mn, mx);
        }
        if self.aff(n) == Aff::Aucun {
            return (0.0, 0.0);
        }
        let marges = s.marge[1].fixe().unwrap_or(0.0) + s.marge[3].fixe().unwrap_or(0.0);
        let horiz = s.bord_eff(1) + s.bord_eff(3) + s.remb[1].fixe().unwrap_or(0.0) + s.remb[3].fixe().unwrap_or(0.0);
        let expl = if s.l.est_val() { s.l.fixe() } else if self.remplace(n) { self.largeur_explicite(n, 0.0) } else { None };
        if let Some(w) = expl {
            let bw = if s.boite_bord && s.l.est_val() { w.max(horiz) } else { w + horiz };
            return (bw + marges, bw + marges);
        }
        let (mut mn, mut mx) = self.intr_contenu(n);
        let adj = if s.boite_bord { horiz } else { 0.0 };
        if let Some(m) = s.l_max.fixe() {
            mx = mx.min(m - adj);
            mn = mn.min(m - adj);
        }
        if let Some(m) = s.l_min.fixe() {
            mn = mn.max(m - adj);
            mx = mx.max(m - adj);
        }
        (mn + horiz + marges, mx + horiz + marges)
    }

    fn intr_contenu(&mut self, n: usize) -> (f32, f32) {
        let st = self.s;
        let s = &st[n];
        if self.remplace(n) {
            let w = self.taille_remplace(n).0;
            return (w, w);
        }
        match s.aff {
            Aff::Flex | Aff::FlexEnLigne => {
                let gc = s.ecart.1.fixe().unwrap_or(0.0);
                let (mut a, mut b) = (0f32, 0f32);
                let enf = self.enfants_utiles(n);
                for &c in &enf {
                    let (mn, mx) = self.intr(c);
                    if s.colonne {
                        a = a.max(mn);
                        b = b.max(mx);
                    } else {
                        a = if s.enrouler { a.max(mn) } else { a + mn };
                        b += mx;
                    }
                }
                if !s.colonne && enf.len() > 1 {
                    let g = gc * (enf.len() - 1) as f32;
                    b += g;
                    if !s.enrouler {
                        a += g;
                    }
                }
                (a, b)
            }
            Aff::Grille | Aff::GrilleEnLigne => {
                let nc = self.pistes(s, 0.0, 0.0).len().max(1) as f32;
                let gc = s.ecart.1.fixe().unwrap_or(0.0) * (nc - 1.0);
                let (mut a, mut b) = (0f32, 0f32);
                for c in self.enfants_utiles(n) {
                    let (mn, mx) = self.intr(c);
                    a = a.max(mn);
                    b = b.max(mx);
                }
                (a * nc + gc, b * nc + gc)
            }
            Aff::Table => {
                let sp = if s.fusion { 0.0 } else { 2.0 };
                let (lignes, _) = self.lignes_table(n);
                let (mut a, mut b) = (0f32, 0f32);
                for r in lignes {
                    let cells = self.cellules(r);
                    let (mut sa, mut sb) = (0f32, 0f32);
                    for &c in &cells {
                        let (mn, mx) = self.intr(c);
                        sa += mn + sp;
                        sb += mx + sp;
                    }
                    a = a.max(sa + sp);
                    b = b.max(sb + sp);
                }
                (a, b)
            }
            _ => {
                let d = self.d;
                let (mut r0, mut r1) = (0f32, 0f32);
                let (mut c0, mut c1) = (0f32, 0f32);
                for &c in &d.n[n].enfants {
                    if self.aff(c) == Aff::Aucun {
                        continue;
                    }
                    if self.est_bloc(c) || d.n[c].balise == "br" {
                        r0 = r0.max(c0);
                        r1 = r1.max(c1);
                        c0 = 0.0;
                        c1 = 0.0;
                        if d.n[c].balise == "br" {
                            continue;
                        }
                        let (mn, mx) = self.intr(c);
                        r0 = r0.max(mn);
                        r1 = r1.max(mx);
                    } else {
                        let (mn, mx) = self.intr(c);
                        c0 = c0.max(mn);
                        c1 += mx;
                    }
                }
                (r0.max(c0), r1.max(c1))
            }
        }
    }

    // -----------------------------------------------------------------------
    // Boîtes
    // -----------------------------------------------------------------------

    /// Place la boîte de marge de `n` en (x, y). Renvoie (hauteur de la boîte
    /// de bord, ligne de base absolue de la première ligne).
    fn boite(&mut self, n: usize, x: f32, y: f32, g: &Geo, out: &mut Vec<Cmd>, force_h: Option<f32>) -> (f32, Option<f32>) {
        let st = self.s;
        let s = &st[n];
        let bx = x + g.m[3];
        let by = y + g.m[0];
        let cx = bx + g.b[3] + g.p[3];
        let cy = by + g.b[0] + g.p[0];
        let a_img_fond = s.visible && !self.sans_fond.contains(&n) && self.image_de(n, true).is_some();
        let a_fond = s.visible && s.fond >> 24 != 0 && !self.sans_fond.contains(&n);
        let a_bord = s.visible && (0..4).any(|k| g.b[k] > 0.0 && s.bord_c[k].is_some_and(|c| c >> 24 != 0));
        let debut = out.len();
        let nb = a_fond as usize + if a_bord { 4 } else { 0 };
        for _ in 0..nb {
            out.push(Cmd::Rien);
        }
        let sauv = self.lien;
        self.nouveau_lien(n);
        let vert = g.vert();
        let corr = |h: f32| if s.boite_bord { (h - vert).max(0.0) } else { h };
        let h_expl = s.h.fixe().map(corr);
        let h_min = s.h_min.fixe().map(corr).unwrap_or(0.0);
        let h_def = h_expl.or(force_h.map(|f| (f - vert).max(0.0))).or(if h_min > 0.0 { Some(h_min) } else { None });
        let (hc, base) = self.contenu(n, cx, cy, g.w, out, h_def);
        let mut h = h_expl.unwrap_or(hc).max(h_min);
        if let Some(f) = force_h {
            h = h.max(f - vert);
        }
        let hb = h + vert;
        let (ix, iy, iw, ih) = (bx.round() as i32, by.round() as i32, g.bw().round() as i32, hb.round() as i32);
        let r = s.rayon.res(g.bw().min(hb)).clamp(0.0, 4000.0) as i16;
        let mut k = debut;
        let mut apres_fond = debut;
        if a_bord {
            let c = |i: usize| s.bord_c[i].unwrap_or(0);
            let uni = (0..4).all(|i| g.b[i] == g.b[0] && c(i) == c(0));
            let b0 = g.b[0].round() as i32;
            if uni && r > 0 && a_fond && s.fond >> 24 == 255 {
                out[k] = Cmd::Rect { x: ix, y: iy, w: iw, h: ih, c: c(0), r };
                out[k + 1] = Cmd::Rect { x: ix + b0, y: iy + b0, w: iw - 2 * b0, h: ih - 2 * b0, c: s.fond, r: (r - b0 as i16).max(0) };
                apres_fond = debut + 2;
            } else {
                if a_fond {
                    out[k] = Cmd::Rect { x: ix, y: iy, w: iw, h: ih, c: s.fond, r };
                    k += 1;
                }
                let bt = g.b.map(|v| v.round() as i32);
                if bt[0] > 0 {
                    out[k] = Cmd::Rect { x: ix, y: iy, w: iw, h: bt[0], c: c(0), r: 0 };
                }
                if bt[2] > 0 {
                    out[k + 1] = Cmd::Rect { x: ix, y: iy + ih - bt[2], w: iw, h: bt[2], c: c(2), r: 0 };
                }
                if bt[3] > 0 {
                    out[k + 2] = Cmd::Rect { x: ix, y: iy + bt[0], w: bt[3], h: ih - bt[0] - bt[2], c: c(3), r: 0 };
                }
                if bt[1] > 0 {
                    out[k + 3] = Cmd::Rect { x: ix + iw - bt[1], y: iy + bt[0], w: bt[1], h: ih - bt[0] - bt[2], c: c(1), r: 0 };
                }
                apres_fond = debut + a_fond as usize + 4;
            }
        } else if a_fond {
            out[k] = Cmd::Rect { x: ix, y: iy, w: iw, h: ih, c: s.fond, r };
            apres_fond = debut + 1;
        }
        if a_img_fond {
            if let Some(im) = self.image_de(n, true) {
                let id = self.pousser_image(&im);
                // Couverture : l'image remplit la boîte, centrée, le surplus est coupé.
                let (sw, sh) = (im.w.max(1) as f32, im.h.max(1) as f32);
                let ech = (iw as f32 / sw).max(ih as f32 / sh);
                let dw = (sw * ech).round() as i32;
                let dh = (sh * ech).round() as i32;
                out.insert(
                    apres_fond,
                    Cmd::Image {
                        x: ix + (iw - dw) / 2,
                        y: iy + (ih - dh) / 2,
                        w: dw,
                        h: dh,
                        id,
                        cx: ix,
                        cy: iy,
                        cw: iw,
                        ch: ih,
                    },
                );
                apres_fond += 1;
            }
        }
        if n == 0 || s.position != 0 || self.d.n[n].balise == "html" || self.d.n[n].balise == "body" {
            self.peindre_absolus(n, cx, cy, g.w, h, out, apres_fond);
        }
        if s.aff == Aff::Liste && s.puce != 0 && s.visible {
            self.puce(n, cx, cy, base, out);
        }
        if self.lien != 0 {
            out.push(Cmd::Zone { x: ix, y: iy, w: iw, h: ih, lien: self.lien });
        }
        self.lien = sauv;
        (hb, base)
    }

    fn collecter_abs(&self, n: usize, out: &mut Vec<usize>) {
        for &c in &self.d.n[n].enfants {
            let p = self.s[c].position;
            if p >= 2 {
                if self.s[c].visible && self.s[c].aff != Aff::Aucun {
                    out.push(c);
                }
            } else if p == 0 {
                self.collecter_abs(c, out);
            }
        }
    }

    /// Place les descendants `absolute` / `fixed` dans la boîte de contenu.
    fn peindre_absolus(&mut self, n: usize, cbx: f32, cby: f32, cbw: f32, cbh: f32, out: &mut Vec<Cmd>, mut idx: usize) {
        let mut abs = Vec::new();
        self.collecter_abs(n, &mut abs);
        for a in abs {
            let s = self.s[a].clone();
            let left = if s.inset[3].est_val() { s.inset[3].res(cbw) } else { 0.0 };
            let top = if s.inset[0].est_val() { s.inset[0].res(cbh) } else { 0.0 };
            let droite = s.inset[1];
            let bas = s.inset[2];
            let mut w = if s.l.est_val() {
                s.l.res(cbw)
            } else if droite.est_val() && s.inset[3].est_val() {
                (cbw - left - droite.res(cbw)).max(0.0)
            } else {
                self.taille_remplace(a).0
            };
            let mut h = if s.h.est_val() {
                s.h.res(cbh)
            } else if bas.est_val() && s.inset[0].est_val() {
                (cbh - top - bas.res(cbh)).max(0.0)
            } else {
                self.taille_remplace(a).1
            };
            if w <= 0.0 {
                w = cbw;
            }
            if h <= 0.0 {
                h = cbh;
            }
            let x = cbx + left;
            let y = cby + top;
            let debut = out.len();
            if self.remplace(a) {
                let _ = self.controle(a, x, y, w, out);
            } else {
                let g = self.geo(a, cbw, Mode::Fixe(w));
                let _ = self.boite(a, x, y, &g, out, Some(h));
            }
            let nouveaux: Vec<Cmd> = out.drain(debut..).collect();
            let n_ins = nouveaux.len();
            for (k, c) in nouveaux.into_iter().enumerate() {
                out.insert(idx + k, c);
            }
            idx += n_ins;
        }
    }

    fn puce(&mut self, n: usize, cx: f32, cy: f32, base: Option<f32>, out: &mut Vec<Cmd>) {
        let d = self.d;
        let s = &self.s[n];
        let num;
        let t: &str = match s.puce {
            1 => "•",
            2 => "◦",
            3 => "▪",
            _ => {
                let p = d.n[n].parent;
                let mut k: i32 = d.n[p].attr("start").and_then(|x| x.parse().ok()).unwrap_or(1);
                for &f in &d.n[p].enfants {
                    if f == n {
                        break;
                    }
                    if !d.n[f].est_texte() && self.s[f].aff == Aff::Liste {
                        k += 1;
                    }
                }
                num = match s.puce {
                    5 => alloc::format!("{}.", (b'a' + ((k - 1).rem_euclid(26)) as u8) as char),
                    6 => alloc::format!("{}.", (b'A' + ((k - 1).rem_euclid(26)) as u8) as char),
                    _ => alloc::format!("{}.", k),
                };
                &num
            }
        };
        let pi = police(s);
        let w = POLICES[pi as usize].largeur(t) as f32;
        let y = base.unwrap_or(cy + metriques(s).0);
        let deb = self.texte.len() as u32;
        self.texte.push_str(t);
        out.push(Cmd::Texte { x: (cx - w - 7.0).round() as i32, y: y.round() as i32, deb, fin: self.texte.len() as u32, c: sur(s.derriere, s.couleur), p: pi });
    }

    fn contenu(&mut self, n: usize, cx: f32, cy: f32, w: f32, out: &mut Vec<Cmd>, h_def: Option<f32>) -> (f32, Option<f32>) {
        if self.remplace(n) {
            return self.controle(n, cx, cy, w, out);
        }
        match self.s[n].aff {
            Aff::Flex | Aff::FlexEnLigne => self.flex(n, cx, cy, w, out, h_def),
            Aff::Grille | Aff::GrilleEnLigne => self.grille(n, cx, cy, w, out),
            Aff::Table => self.table(n, cx, cy, w, out),
            _ => self.flux(n, cx, cy, w, out),
        }
    }

    /// Flux normal : blocs empilés (marges fusionnées) et suites de contenu en ligne.
    fn flux(&mut self, n: usize, cx: f32, cy: f32, w: f32, out: &mut Vec<Cmd>) -> (f32, Option<f32>) {
        let d = self.d;
        let enf = &d.n[n].enfants;
        let mut y = 0f32;
        let mut mb = 0f32;
        let mut base = None;
        let mut i = 0;
        while i < enf.len() {
            let c = enf[i];
            if self.aff(c) == Aff::Aucun {
                i += 1;
                continue;
            }
            if self.est_bloc(c) {
                let g = self.geo(c, w, Mode::Remplir);
                let mt = g.m[0];
                let col = if mb >= 0.0 && mt >= 0.0 { mb.max(mt) } else if mb < 0.0 && mt < 0.0 { mb.min(mt) } else { mb + mt };
                let (hb, b) = self.boite(c, cx, cy + y + col - mt, &g, out, None);
                if base.is_none() {
                    base = b;
                }
                y += col + hb;
                mb = g.m[2];
                i += 1;
            } else {
                let mut j = i;
                while j < enf.len() && !self.est_bloc(enf[j]) {
                    j += 1;
                }
                let (h, b) = self.en_ligne(n, &enf[i..j], cx, cy + y + mb, w, out);
                if h > 0.0 {
                    y += mb + h;
                    mb = 0.0;
                    if base.is_none() {
                        base = b;
                    }
                }
                i = j;
            }
        }
        (y + mb.max(0.0), base)
    }

    fn en_ligne(&mut self, n: usize, noeuds: &[usize], cx: f32, cy: f32, w: f32, out: &mut Vec<Cmd>) -> (f32, Option<f32>) {
        let s = &self.s[n];
        let mut l = Lignes { x0: cx, y: cy, w, aligne: s.aligne, items: Vec::new(), cx: 0.0, espace: false, strut: metriques(s), base: None };
        for &c in noeuds {
            self.inl(c, &mut l, out);
        }
        l.vider(out, false);
        (l.y - cy, l.base)
    }

    fn inl(&mut self, c: usize, l: &mut Lignes, out: &mut Vec<Cmd>) {
        let d = self.d;
        let nd = &d.n[c];
        if nd.est_texte() {
            self.mots(c, l, out);
            return;
        }
        if self.aff(c) == Aff::Aucun {
            return;
        }
        if nd.balise == "br" {
            l.vider(out, true);
            return;
        }
        if self.est_bloc(c) {
            l.vider(out, false);
            let g = self.geo(c, l.w, Mode::Remplir);
            let (hb, b) = self.boite(c, l.x0, l.y, &g, out, None);
            if l.base.is_none() {
                l.base = b;
            }
            l.y += g.m[0] + hb + g.m[2];
            return;
        }
        if self.atomique(c) {
            let g = self.geo(c, l.w, Mode::Ajuster);
            let mut tmp = Vec::new();
            let (hb, b) = self.boite(c, 0.0, 0.0, &g, &mut tmp, None);
            let oh = g.m[0] + hb + g.m[2];
            let (asc, desc) = match b {
                Some(b) if !self.remplace(c) || d.n[c].balise != "img" => (b, (oh - b).max(0.0)),
                _ => (oh, 0.0),
            };
            let ow = g.ow();
            let ps = &self.s[nd.parent];
            let esp = POLICES[police(ps) as usize].largeur(" ") as f32;
            let mut sp = if l.espace && l.cx > 0.0 { esp } else { 0.0 };
            if l.cx > 0.0 && l.cx + sp + ow > l.w + 0.5 && ps.blanc != 1 && ps.blanc != 2 {
                l.vider(out, false);
                sp = 0.0;
            }
            l.items.push(Item { x: l.cx + sp, w: ow, asc, desc, k: Genre::Boite(tmp) });
            l.cx += sp + ow;
            l.espace = false;
            return;
        }
        let sauv = self.lien;
        self.nouveau_lien(c);
        for &e in &nd.enfants {
            self.inl(e, l, out);
        }
        self.lien = sauv;
    }

    fn mots(&mut self, t: usize, l: &mut Lignes, out: &mut Vec<Cmd>) {
        let st = self.s;
        let d = self.d;
        let s = &st[t];
        let pi = police(s);
        let p = POLICES[pi as usize];
        let (asc, desc) = metriques(s);
        let ts = Ts {
            pi,
            c: if s.visible { sur(s.derriere, s.couleur) } else { 0 },
            asc,
            desc,
            esp: p.largeur(" ") as f32,
            lien: self.lien,
            sl: s.souligne,
            br: s.barre,
            nowrap: s.blanc == 1 || s.blanc == 2,
        };
        let txt = transformer(&d.n[t].texte, s.casse);
        if s.blanc >= 2 {
            for (k, ligne) in txt.split('\n').enumerate() {
                if k > 0 {
                    l.vider(out, true);
                }
                if s.blanc == 2 {
                    if !ligne.is_empty() {
                        let ligne = ligne.replace('\t', "    ");
                        if ligne.starts_with(' ') && l.cx == 0.0 {
                            // espaces de tête conservés
                        }
                        self.mot(&ligne, l, out, &ts, p);
                    }
                } else {
                    for (j, m) in ligne.split(' ').enumerate() {
                        if j > 0 {
                            l.espace = true;
                        }
                        if !m.is_empty() {
                            self.mot(m, l, out, &ts, p);
                        }
                    }
                }
            }
            return;
        }
        for (k, m) in txt.split(|c: char| c.is_ascii_whitespace()).enumerate() {
            if k > 0 {
                l.espace = true;
            }
            if !m.is_empty() {
                self.mot(m, l, out, &ts, p);
            }
        }
    }

    fn pousser(&mut self, m: &str, x: f32, w: f32, l: &mut Lignes, ts: &Ts) {
        let deb = self.texte.len() as u32;
        self.texte.push_str(m);
        let fin = self.texte.len() as u32;
        l.items.push(Item { x, w, asc: ts.asc, desc: ts.desc, k: Genre::Mot { deb, fin, c: ts.c, p: ts.pi, sl: ts.sl, br: ts.br, lien: ts.lien } });
    }

    fn mot(&mut self, m: &str, l: &mut Lignes, out: &mut Vec<Cmd>, ts: &Ts, p: &Police) {
        let lw = p.largeur(m) as f32;
        let mut sp = if l.espace && l.cx > 0.0 { ts.esp } else { 0.0 };
        if l.cx > 0.0 && l.cx + sp + lw > l.w + 0.5 && !ts.nowrap {
            l.vider(out, false);
            sp = 0.0;
        }
        if lw > l.w && !ts.nowrap && l.w > 24.0 {
            // mot plus large que la ligne (adresse, chaîne…) : coupé
            let mut deb = 0;
            let mut acc = 0f32;
            for (i, ch) in m.char_indices() {
                let cw = p.glyphe(ch).or_else(|| p.glyphe('?')).map(|g| g.avance as f32 / 64.0).unwrap_or(0.0);
                if acc + cw > l.w - l.cx && i > deb {
                    self.pousser(&m[deb..i], l.cx + sp, acc, l, ts);
                    l.cx += sp + acc;
                    l.vider(out, false);
                    sp = 0.0;
                    deb = i;
                    acc = 0.0;
                }
                acc += cw;
            }
            self.pousser(&m[deb..], l.cx + sp, acc, l, ts);
            l.cx += sp + acc;
            l.espace = false;
            return;
        }
        self.pousser(m, l.cx + sp, lw, l, ts);
        l.cx += sp + lw;
        l.espace = false;
    }

    // -----------------------------------------------------------------------
    // Flex
    // -----------------------------------------------------------------------

    fn geo_marges(&self, c: usize, cb: f32) -> Geo {
        let s = &self.s[c];
        let mut g = Geo::default();
        for k in 0..4 {
            g.m[k] = s.marge[k].res(cb);
            g.b[k] = s.bord_eff(k);
            g.p[k] = s.remb[k].res(cb).max(0.0);
        }
        g
    }

    /// Place des boîtes calculées à l'origine dans `out`.
    fn poser(out: &mut Vec<Cmd>, cmds: Vec<Cmd>, x: f32, y: f32) {
        let (dx, dy) = (x.round() as i32, y.round() as i32);
        for mut c in cmds {
            c.decaler(dx, dy);
            out.push(c);
        }
    }

    fn flex(&mut self, n: usize, cx: f32, cy: f32, w: f32, out: &mut Vec<Cmd>, h_def: Option<f32>) -> (f32, Option<f32>) {
        let st = self.s;
        let d = self.d;
        let s = &st[n];
        let items = self.enfants_utiles(n);
        let gl = s.ecart.0.res(h_def.unwrap_or(0.0));
        let gc = s.ecart.1.res(w);
        if s.colonne {
            return self.flex_colonne(n, &items, cx, cy, w, out, h_def, gl);
        }
        struct Fi {
            n: usize,
            texte: bool,
            g: Geo,
            hyp: f32,
            min: f32,
            max: f32,
            grow: f32,
            shrink: f32,
            auto_g: bool,
            auto_d: bool,
        }
        let mut fis: Vec<Fi> = Vec::with_capacity(items.len());
        for &c in &items {
            if d.n[c].est_texte() {
                let (mn, mx) = self.intr(c);
                fis.push(Fi { n: c, texte: true, g: Geo::default(), hyp: mx.min(w), min: mn.min(w), max: f32::MAX, grow: 0.0, shrink: 1.0, auto_g: false, auto_d: false });
                continue;
            }
            let cs = &st[c];
            let g = self.geo_marges(c, w);
            let horiz = g.horiz();
            let adj = |v: f32| if cs.boite_bord { (v - horiz).max(0.0) } else { v.max(0.0) };
            let (mn, mx) = self.intr_contenu(c);
            let expl = self.largeur_explicite(c, w);
            let base = if cs.base_flex.est_val() { adj(cs.base_flex.res(w)) } else if let Some(x) = expl { x } else { mx };
            let min = if cs.l_min.est_val() { adj(cs.l_min.res(w)) } else if let Some(x) = expl { mn.min(x) } else { mn };
            let max = if cs.l_max.est_val() { adj(cs.l_max.res(w)) } else { f32::MAX };
            let hyp = base.min(max).max(min);
            fis.push(Fi { n: c, texte: false, g, hyp, min, max, grow: cs.croissance, shrink: cs.retrait, auto_g: cs.marge[3].auto(), auto_d: cs.marge[1].auto() });
        }
        let externe = |f: &Fi, t: f32| t + f.g.horiz() + f.g.m[1] + f.g.m[3];
        let mut lignes: Vec<(usize, usize)> = Vec::new();
        let mut deb = 0;
        let mut somme = 0f32;
        for (i, f) in fis.iter().enumerate() {
            let o = externe(f, f.hyp);
            if s.enrouler && i > deb && somme + gc + o > w + 0.5 {
                lignes.push((deb, i));
                deb = i;
                somme = o;
            } else {
                somme += if i > deb { gc + o } else { o };
            }
        }
        if deb < fis.len() {
            lignes.push((deb, fis.len()));
        }
        let nl = lignes.len();
        let mut y = 0f32;
        let mut base_c = None;
        for (li, &(a, b)) in lignes.iter().enumerate() {
            let k = b - a;
            let mut t: Vec<f32> = fis[a..b].iter().map(|f| f.hyp).collect();
            let occupe = |t: &[f32]| -> f32 { fis[a..b].iter().zip(t).map(|(f, &x)| externe(f, x)).sum::<f32>() + gc * (k as f32 - 1.0) };
            let mut libre = w - occupe(&t);
            if libre > 0.0 {
                let tg: f32 = fis[a..b].iter().map(|f| f.grow).sum();
                if tg > 0.0 {
                    for (i, f) in fis[a..b].iter().enumerate() {
                        t[i] = (t[i] + libre * f.grow / tg).min(f.max);
                    }
                    libre = w - occupe(&t);
                }
            } else if libre < 0.0 {
                let ts: f32 = fis[a..b].iter().map(|f| f.shrink * f.hyp).sum();
                if ts > 0.0 {
                    for (i, f) in fis[a..b].iter().enumerate() {
                        t[i] = (t[i] + libre * f.shrink * f.hyp / ts).max(f.min);
                    }
                    libre = w - occupe(&t);
                }
            }
            let nauto = fis[a..b].iter().map(|f| f.auto_g as usize + f.auto_d as usize).sum::<usize>();
            let mut marge_auto = 0.0;
            let (mut x, mut sup) = (0f32, 0f32);
            if libre > 0.0 && nauto > 0 {
                marge_auto = libre / nauto as f32;
            } else if libre > 0.0 {
                match s.justifier {
                    1 => x = libre / 2.0,
                    2 => x = libre,
                    3 if k > 1 => sup = libre / (k as f32 - 1.0),
                    3 => {}
                    4 => {
                        sup = libre / k as f32;
                        x = sup / 2.0;
                    }
                    5 => {
                        sup = libre / (k as f32 + 1.0);
                        x = sup;
                    }
                    _ => {}
                }
            }
            struct Bx {
                cmds: Vec<Cmd>,
                x: f32,
                oh: f32,
                base: Option<f32>,
                g: Geo,
            }
            let mut boites: Vec<Bx> = Vec::with_capacity(k);
            for i in a..b {
                let f = &fis[i];
                if f.auto_g {
                    x += marge_auto;
                }
                let mut tmp = Vec::new();
                let (oh, bs, g) = if f.texte {
                    let (h, bs) = self.en_ligne(n, &[f.n], 0.0, 0.0, t[i - a], &mut tmp);
                    (h, bs, Geo::default())
                } else {
                    let g = self.geo(f.n, w, Mode::Fixe(t[i - a] + f.g.horiz()));
                    let (hb, bs) = self.boite(f.n, 0.0, 0.0, &g, &mut tmp, None);
                    (g.m[0] + hb + g.m[2], bs, g)
                };
                boites.push(Bx { cmds: tmp, x, oh, base: bs, g });
                x += externe(f, t[i - a]) + gc + sup;
                if f.auto_d {
                    x += marge_auto;
                }
            }
            let mut lh = boites.iter().map(|b| b.oh).fold(0.0, f32::max);
            if nl == 1 {
                if let Some(hd) = h_def {
                    lh = lh.max(hd);
                }
            }
            let base_max = boites.iter().filter_map(|b| b.base).fold(0.0, f32::max);
            for (i, bx) in boites.into_iter().enumerate() {
                let f = &fis[a + i];
                let al = if f.texte { s.aligner } else if st[f.n].aligner_soi == 255 { s.aligner } else { st[f.n].aligner_soi };
                let mut cmds = bx.cmds;
                let mut oh = bx.oh;
                let mut bs = bx.base;
                if al == 0 && !f.texte && st[f.n].h.auto() && oh < lh - 0.5 && self.a_decor(f.n) {
                    cmds.clear();
                    let (_, b2) = self.boite(f.n, 0.0, 0.0, &bx.g, &mut cmds, Some(lh - bx.g.m[0] - bx.g.m[2]));
                    oh = lh;
                    bs = b2;
                }
                let dy = match al {
                    2 => (lh - oh) / 2.0,
                    3 => lh - oh,
                    4 => bs.map(|b| base_max - b).unwrap_or(0.0),
                    _ => 0.0,
                };
                if base_c.is_none() {
                    base_c = bs.map(|b| b + cy + y + dy);
                }
                Self::poser(out, cmds, cx + bx.x, cy + y + dy);
            }
            y += lh + if li + 1 < nl { gl } else { 0.0 };
        }
        (y, base_c)
    }

    #[allow(clippy::too_many_arguments)]
    fn flex_colonne(&mut self, n: usize, items: &[usize], cx: f32, cy: f32, w: f32, out: &mut Vec<Cmd>, h_def: Option<f32>, gl: f32) -> (f32, Option<f32>) {
        let st = self.s;
        let d = self.d;
        let s = &st[n];
        let mut boites: Vec<(Vec<Cmd>, f32, f32, Option<f32>)> = Vec::new();
        for &c in items {
            let mut tmp = Vec::new();
            if d.n[c].est_texte() {
                let (h, b) = self.en_ligne(n, &[c], 0.0, 0.0, w, &mut tmp);
                boites.push((tmp, 0.0, h, b));
                continue;
            }
            let cs = &st[c];
            let al = if cs.aligner_soi == 255 { s.aligner } else { cs.aligner_soi };
            let (g, dx) = if al == 0 || al == 4 || cs.l.est_val() {
                (self.geo(c, w, Mode::Remplir), 0.0)
            } else {
                let g = self.geo(c, w, Mode::Ajuster);
                let reste = (w - g.ow()).max(0.0);
                (g, if al == 2 { reste / 2.0 } else if al == 3 { reste } else { 0.0 })
            };
            let (hb, b) = self.boite(c, 0.0, 0.0, &g, &mut tmp, None);
            boites.push((tmp, dx, g.m[0] + hb + g.m[2], b));
        }
        let k = boites.len();
        let total: f32 = boites.iter().map(|b| b.2).sum::<f32>() + gl * (k.max(1) as f32 - 1.0);
        let libre = h_def.map_or(0.0, |h| (h - total).max(0.0));
        let (mut y, mut sup) = (0f32, 0f32);
        match s.justifier {
            1 => y = libre / 2.0,
            2 => y = libre,
            3 if k > 1 => sup = libre / (k as f32 - 1.0),
            4 if k > 0 => {
                sup = libre / k as f32;
                y = sup / 2.0;
            }
            5 => {
                sup = libre / (k as f32 + 1.0);
                y = sup;
            }
            _ => {}
        }
        let mut base = None;
        for (cmds, dx, oh, b) in boites {
            if base.is_none() {
                base = b.map(|v| v + cy + y);
            }
            Self::poser(out, cmds, cx + dx, cy + y);
            y += oh + gl + sup;
        }
        (total.max(0.0), base)
    }

    // -----------------------------------------------------------------------
    // Grille
    // -----------------------------------------------------------------------

    fn pistes(&self, s: &Style, w: f32, gc: f32) -> Vec<f32> {
        let Some(src) = &s.colonnes else { return vec![w] };
        #[derive(Clone, Copy)]
        enum P {
            Fixe(f32),
            Fr(f32, f32),
        }
        let em = s.taille;
        let ctx = self.ctx;
        let piste = |t: &str| -> Option<P> {
            let t = t.trim();
            if let Some(f) = t.strip_suffix("fr") {
                return f.parse().ok().map(|x| P::Fr(x, 0.0));
            }
            if matches!(t, "auto" | "min-content" | "max-content") || t.starts_with("fit-content") {
                return Some(P::Fr(1.0, 0.0));
            }
            if let Some(inner) = t.strip_prefix("minmax(") {
                let inner = inner.strip_suffix(')').unwrap_or(inner);
                let (a, b) = inner.split_once(',')?;
                let min = lon(a.trim(), em, ctx).map(|l| l.res(w)).unwrap_or(0.0);
                let b = b.trim();
                if let Some(f) = b.strip_suffix("fr") {
                    return Some(P::Fr(f.parse().unwrap_or(1.0), min));
                }
                if b == "auto" || b.ends_with("content") {
                    return Some(P::Fr(1.0, min));
                }
                return lon(b, em, ctx).map(|l| P::Fixe(l.res(w).max(min)));
            }
            lon(t, em, ctx).filter(|l| l.est_val()).map(|l| P::Fixe(l.res(w)))
        };
        let mut l: Vec<P> = Vec::new();
        for j in jetons(src) {
            if let Some(inner) = j.strip_prefix("repeat(") {
                let inner = inner.strip_suffix(')').unwrap_or(inner);
                let Some((nb, motif)) = inner.split_once(',') else { continue };
                let ps: Vec<P> = jetons(motif.trim()).iter().filter_map(|x| piste(x)).collect();
                if ps.is_empty() {
                    continue;
                }
                let nb = nb.trim();
                let count = if nb == "auto-fill" || nb == "auto-fit" {
                    let min: f32 = ps.iter().map(|p| match p { P::Fixe(x) => *x, P::Fr(_, m) => *m }).sum::<f32>().max(1.0);
                    (((w + gc) / (min + gc * ps.len() as f32)).floor() as usize).max(1)
                } else {
                    nb.parse().unwrap_or(1)
                };
                for _ in 0..count.min(48) {
                    l.extend_from_slice(&ps);
                }
            } else if let Some(p) = piste(j) {
                l.push(p);
            }
        }
        if l.is_empty() {
            return vec![w];
        }
        let fixe: f32 = l.iter().map(|p| if let P::Fixe(x) = p { *x } else { 0.0 }).sum();
        let fr: f32 = l.iter().map(|p| if let P::Fr(f, _) = p { *f } else { 0.0 }).sum();
        let reste = (w - fixe - gc * (l.len() as f32 - 1.0)).max(0.0);
        l.iter().map(|p| match *p {
            P::Fixe(x) => x,
            P::Fr(f, m) => if fr > 0.0 { (reste * f / fr).max(m) } else { m },
        }).collect()
    }

    fn grille(&mut self, n: usize, cx: f32, cy: f32, w: f32, out: &mut Vec<Cmd>) -> (f32, Option<f32>) {
        let st = self.s;
        let d = self.d;
        let s = &st[n];
        let gc = s.ecart.1.res(w);
        let gl = s.ecart.0.res(0.0);
        let pistes = self.pistes(s, w, gc);
        let nc = pistes.len().max(1);
        let mut xs = Vec::with_capacity(nc + 1);
        let mut acc = 0.0;
        for p in &pistes {
            xs.push(acc);
            acc += p + gc;
        }
        let items = self.enfants_utiles(n);
        let mut rangs: Vec<Vec<(usize, usize, usize)>> = vec![Vec::new()];
        let mut col = 0;
        for &c in &items {
            let sp = if d.n[c].est_texte() {
                1
            } else {
                match st[c].travee {
                    0 => 1,
                    u16::MAX => nc,
                    x => (x as usize).min(nc),
                }
            };
            if col + sp > nc && col > 0 {
                rangs.push(Vec::new());
                col = 0;
            }
            rangs.last_mut().unwrap().push((c, col, sp));
            col += sp;
            if col >= nc {
                rangs.push(Vec::new());
                col = 0;
            }
        }
        let mut y = 0f32;
        let mut base = None;
        let mut premier = true;
        for rang in rangs.iter().filter(|r| !r.is_empty()) {
            if !premier {
                y += gl;
            }
            premier = false;
            let mut boites = Vec::with_capacity(rang.len());
            for &(c, col, sp) in rang {
                let cw: f32 = pistes[col..col + sp].iter().sum::<f32>() + gc * (sp as f32 - 1.0);
                let mut tmp = Vec::new();
                if d.n[c].est_texte() {
                    let (h, b) = self.en_ligne(n, &[c], 0.0, 0.0, cw, &mut tmp);
                    boites.push((c, tmp, col, h, b, Geo::default(), true));
                } else {
                    let g = self.geo(c, cw, Mode::Remplir);
                    let (hb, b) = self.boite(c, 0.0, 0.0, &g, &mut tmp, None);
                    boites.push((c, tmp, col, g.m[0] + hb + g.m[2], b, g, false));
                }
            }
            let rh = boites.iter().map(|b| b.3).fold(0.0, f32::max);
            for (c, mut cmds, col, mut oh, mut b, g, texte) in boites {
                let al = if texte || st[c].aligner_soi == 255 { s.aligner } else { st[c].aligner_soi };
                if !texte && al == 0 && st[c].h.auto() && oh < rh - 0.5 && self.a_decor(c) {
                    cmds.clear();
                    let (_, b2) = self.boite(c, 0.0, 0.0, &g, &mut cmds, Some(rh - g.m[0] - g.m[2]));
                    b = b2;
                    oh = rh;
                }
                let dy = match al {
                    2 => (rh - oh) / 2.0,
                    3 => rh - oh,
                    _ => 0.0,
                };
                if base.is_none() {
                    base = b.map(|v| v + cy + y + dy);
                }
                Self::poser(out, cmds, cx + xs[col], cy + y + dy);
            }
            y += rh;
        }
        (y, base)
    }

    // -----------------------------------------------------------------------
    // Tableaux
    // -----------------------------------------------------------------------

    fn lignes_table(&self, n: usize) -> (Vec<usize>, Vec<usize>) {
        let d = self.d;
        let mut lignes = Vec::new();
        let mut legendes = Vec::new();
        for &c in &d.n[n].enfants {
            if d.n[c].est_texte() || self.aff(c) == Aff::Aucun {
                continue;
            }
            if d.n[c].balise == "caption" {
                legendes.push(c);
                continue;
            }
            match self.aff(c) {
                Aff::Ligne => lignes.push(c),
                Aff::Groupe => {
                    for &r in &d.n[c].enfants {
                        if !d.n[r].est_texte() && self.aff(r) == Aff::Ligne {
                            lignes.push(r);
                        }
                    }
                }
                _ => {}
            }
        }
        (lignes, legendes)
    }

    fn cellules(&self, r: usize) -> Vec<usize> {
        self.d.n[r].enfants.iter().copied().filter(|&c| !self.d.n[c].est_texte() && self.aff(c) != Aff::Aucun).collect()
    }

    fn travee(&self, c: usize) -> usize {
        self.d.n[c].attr("colspan").and_then(|x| x.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, 50)
    }

    fn table(&mut self, n: usize, cx: f32, cy: f32, w: f32, out: &mut Vec<Cmd>) -> (f32, Option<f32>) {
        let st = self.s;
        let (lignes, legendes) = self.lignes_table(n);
        let mut y = 0f32;
        for c in legendes {
            let g = self.geo(c, w, Mode::Remplir);
            let (hb, _) = self.boite(c, cx, cy + y, &g, out, None);
            y += g.m[0] + hb + g.m[2];
        }
        let sp = if st[n].fusion { 0.0 } else { 2.0 };
        let rangs: Vec<Vec<usize>> = lignes.iter().map(|&r| self.cellules(r)).collect();
        let nc = rangs.iter().map(|r| r.iter().map(|&c| self.travee(c)).sum::<usize>()).max().unwrap_or(0);
        if nc == 0 {
            return (y, None);
        }
        let mut cmin = vec![0f32; nc];
        let mut cmax = vec![0f32; nc];
        for r in &rangs {
            let mut col = 0;
            for &c in r {
                let t = self.travee(c);
                if t == 1 && col < nc {
                    let (mn, mx) = self.intr(c);
                    cmin[col] = cmin[col].max(mn);
                    cmax[col] = cmax[col].max(mx);
                }
                col += t;
            }
        }
        let dispo = (w - sp * (nc as f32 + 1.0)).max(0.0);
        let (smin, smax): (f32, f32) = (cmin.iter().sum(), cmax.iter().sum());
        let largeurs: Vec<f32> = if smax <= dispo {
            if smax > 0.0 { cmax.iter().map(|x| x * dispo / smax).collect() } else { vec![dispo / nc as f32; nc] }
        } else if smin >= dispo {
            cmin.clone()
        } else {
            (0..nc).map(|i| cmin[i] + (dispo - smin) * (cmax[i] - cmin[i]) / (smax - smin).max(1.0)).collect()
        };
        let mut xs = Vec::with_capacity(nc);
        let mut acc = sp;
        for l in &largeurs {
            xs.push(acc);
            acc += l + sp;
        }
        y += sp;
        let mut base = None;
        for (ri, r) in rangs.iter().enumerate() {
            let mut boites = Vec::new();
            let mut col = 0;
            for &c in r {
                let t = self.travee(c);
                if col >= nc {
                    break;
                }
                let fin = (col + t).min(nc);
                let cw: f32 = largeurs[col..fin].iter().sum::<f32>() + sp * (fin - col - 1) as f32;
                let g = self.geo(c, cw, Mode::Remplir);
                let mut tmp = Vec::new();
                let (hb, b) = self.boite(c, 0.0, 0.0, &g, &mut tmp, None);
                boites.push((c, tmp, col, g.m[0] + hb + g.m[2], b, g));
                col = fin;
            }
            let rh = boites.iter().map(|b| b.3).fold(0.0, f32::max);
            let rs = &st[lignes[ri]];
            if rs.fond >> 24 != 0 && rs.visible {
                out.push(Cmd::Rect { x: cx as i32, y: (cy + y) as i32, w: w as i32, h: rh as i32, c: rs.fond, r: 0 });
            }
            for (c, mut cmds, col, oh, b, g) in boites {
                if oh < rh - 0.5 && self.a_decor(c) {
                    cmds.clear();
                    self.boite(c, 0.0, 0.0, &g, &mut cmds, Some(rh - g.m[0] - g.m[2]));
                }
                if base.is_none() {
                    base = b.map(|v| v + cy + y);
                }
                Self::poser(out, cmds, cx + xs[col], cy + y);
            }
            y += rh + sp;
        }
        (y, base)
    }

    // -----------------------------------------------------------------------
    // Éléments remplacés
    // -----------------------------------------------------------------------

    fn couper<'t>(p: &Police, t: &'t str, w: f32) -> &'t str {
        let mut acc = 0;
        for (i, c) in t.char_indices() {
            acc += p.glyphe(c).map(|g| g.avance).unwrap_or(0);
            if acc as f32 / 64.0 > w {
                return &t[..i];
            }
        }
        t
    }

    fn texte_a(&mut self, t: &str, x: f32, y: f32, c: u32, pi: u8, out: &mut Vec<Cmd>) {
        let deb = self.texte.len() as u32;
        self.texte.push_str(t);
        out.push(Cmd::Texte { x: x.round() as i32, y: y.round() as i32, deb, fin: self.texte.len() as u32, c, p: pi });
    }

    fn controle(&mut self, n: usize, cx: f32, cy: f32, w: f32, out: &mut Vec<Cmd>) -> (f32, Option<f32>) {
        let d = self.d;
        let st = self.s;
        let nd = &d.n[n];
        let s = &st[n];
        let (iw, ih) = self.taille_remplace(n);
        let pi = police(s);
        let p = POLICES[pi as usize];
        let (asc, _) = metriques(s);
        let c = sur(s.derriere, s.couleur);
        let doux = sur(s.derriere, (s.couleur & 0xFFFFFF) | 0x8C00_0000);
        let b = nd.balise.as_str();
        match b {
            "img" | "svg" | "video" | "canvas" | "iframe" | "embed" | "object" => {
                let a_dims = nd.attr("width").is_some() || nd.attr("height").is_some() || s.l.est_val();
                let h = if iw > 0.0 && ih > 0.0 { ih * w / iw } else { ih };
                if !s.visible || b == "svg" {
                    return (h, None);
                }
                if b == "img" {
                    if let Some(im) = self.image_de(n, false) {
                        if w > 0.0 && h > 0.0 {
                            let id = self.pousser_image(&im);
                            let (xi, yi, wi, hi) = (cx as i32, cy as i32, w as i32, h as i32);
                            out.push(Cmd::Image { x: xi, y: yi, w: wi, h: hi, id, cx: xi, cy: yi, cw: wi, ch: hi });
                            return (h, None);
                        }
                    }
                }
                if a_dims && w > 0.0 && h > 0.0 {
                    out.push(Cmd::Rect { x: cx as i32, y: cy as i32, w: w as i32, h: h as i32, c: 0x1E80_8080, r: 4 });
                }
                if b == "img" {
                    let alt = nd.attr("alt").unwrap_or("").trim();
                    if !alt.is_empty() {
                        let t = Self::couper(p, alt, w);
                        if !t.is_empty() {
                            let y = if a_dims { cy + (h / 2.0).min(asc + 4.0).max(asc) } else { cy + asc };
                            self.texte_a(t, cx + if a_dims { 4.0 } else { 0.0 }, y, doux, pi, out);
                        }
                    }
                }
                (h, None)
            }
            "input" => {
                let t = nd.attr("type").unwrap_or("text").to_ascii_lowercase();
                match t.as_str() {
                    "checkbox" | "radio" => {
                        out.push(Cmd::Rect { x: cx as i32, y: cy as i32, w: 13, h: 13, c: 0xFF76_7676, r: if t == "radio" { 6 } else { 2 } });
                        out.push(Cmd::Rect { x: cx as i32 + 1, y: cy as i32 + 1, w: 11, h: 11, c: 0xFFFF_FFFF, r: if t == "radio" { 5 } else { 1 } });
                        if nd.attr("checked").is_some() {
                            out.push(Cmd::Rect { x: cx as i32 + 3, y: cy as i32 + 3, w: 7, h: 7, c: 0xFF0A_84FF, r: if t == "radio" { 3 } else { 1 } });
                        }
                        (13.0, None)
                    }
                    "submit" | "button" | "reset" => {
                        let l = String::from(self.libelle_bouton(n));
                        let lw = p.largeur(&l) as f32;
                        self.texte_a(&l, cx + ((w - lw) / 2.0).max(0.0), cy + asc, c, pi, out);
                        (ih, Some(cy + asc))
                    }
                    _ => {
                        let (txt, coul) = match nd.attr("value").filter(|v| !v.is_empty()) {
                            Some(v) => (String::from(v), c),
                            None => (String::from(nd.attr("placeholder").unwrap_or("")), doux),
                        };
                        let txt = if t == "password" { "•".repeat(txt.chars().count()) } else { txt };
                        let tc = String::from(Self::couper(p, &txt, w));
                        if !tc.is_empty() {
                            self.texte_a(&tc, cx, cy + asc, coul, pi, out);
                        }
                        (ih, Some(cy + asc))
                    }
                }
            }
            "textarea" => {
                let mut contenu = String::new();
                for &e in &nd.enfants {
                    contenu.push_str(&d.n[e].texte);
                }
                let (txt, coul) = if contenu.trim().is_empty() { (String::from(nd.attr("placeholder").unwrap_or("")), doux) } else { (contenu, c) };
                let lh = s.hauteur_ligne();
                let mut y = cy + asc;
                for ligne in txt.lines() {
                    if y > cy + ih {
                        break;
                    }
                    let tc = String::from(Self::couper(p, ligne, w));
                    self.texte_a(&tc, cx, y, coul, pi, out);
                    y += lh;
                }
                (ih, Some(cy + asc))
            }
            "select" => {
                let t = self.texte_select(n);
                let tc = String::from(Self::couper(p, &t, w));
                self.texte_a(&tc, cx, cy + asc, c, pi, out);
                (ih, Some(cy + asc))
            }
            _ => {
                out.push(Cmd::Rect { x: cx as i32, y: cy as i32, w: w as i32, h: ih as i32, c: 0x3080_8080, r: 4 });
                (ih, None)
            }
        }
    }
}

/// Met en page le document pour une largeur de fenêtre donnée.
pub fn mettre_en_page(d: &Dom, s: &[Style], ctx: &Ctx, largeur: f32) -> Rendu {
    mettre_en_page_images(d, s, ctx, largeur, Visuels::vide())
}

pub fn mettre_en_page_images(d: &Dom, s: &[Style], ctx: &Ctx, largeur: f32, vis: Visuels<'_>) -> Rendu {
    let mut m = Moteur {
        d,
        s,
        ctx,
        vis,
        images: Vec::new(),
        texte: String::new(),
        liens: Vec::new(),
        cache: vec![None; d.n.len()],
        lien: 0,
        sans_fond: [usize::MAX; 2],
    };
    let mut out = Vec::new();
    let html = d.n[0].enfants.iter().copied().find(|&c| d.n[c].balise == "html");
    let Some(h) = html else {
        let (hc, _) = m.flux(0, 8.0, 8.0, largeur - 16.0, &mut out);
        return Rendu { cmds: out, texte: m.texte, liens: m.liens, hauteur: hc as i32 + 16, fond: 0xFFFF_FFFF, images: m.images };
    };
    // Le fond de <html> (ou à défaut de <body>) couvre toute la fenêtre.
    let body = d.n[h].enfants.iter().copied().find(|&c| d.n[c].balise == "body");
    let mut fond = s[h].fond;
    m.sans_fond[0] = h;
    if fond >> 24 == 0 {
        if let Some(b) = body {
            if s[b].fond >> 24 != 0 {
                fond = s[b].fond;
                m.sans_fond[1] = b;
            }
        }
    }
    let g = m.geo(h, largeur, Mode::Remplir);
    let (hb, _) = m.boite(h, 0.0, 0.0, &g, &mut out, None);
    Rendu { cmds: out, texte: m.texte, liens: m.liens, hauteur: (g.m[0] + hb + g.m[2]) as i32, fond: sur(0xFFFF_FFFF, fond), images: m.images }
}
