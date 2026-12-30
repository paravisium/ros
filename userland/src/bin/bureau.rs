//! Bureau graphique (compositeur) de R OS — espace utilisateur.
//!
//! Poignées : 0 = écran graphique, 1 = entrées, 2 = infos, 3 = redémarrage,
//! 4.. = zones partagées des applications (une par fenêtre).
//!
//! Chaque application est un programme isolé qui dessine dans sa propre zone ;
//! le bureau les recopie, dessine les décorations (style macOS : coins arrondis,
//! ombres douces, boutons de fenêtre, barre de menus et Dock translucides sur
//! fond flouté, texte lissé), gère le focus et ne transmet clavier et clics qu'à
//! la fenêtre active. Il revérifie tout ce que les applications écrivent.

#![no_std]
#![no_main]

use core::sync::atomic::Ordering;
use ros_user::dessin::{copie32, Toile};
use ros_user::fenetre::{projeter, Entete, EVENEMENTS, EV_CLIC, EV_FERMER, EV_MOLETTE, EV_TAILLE, MAGIC, MAX_PIXELS};
use ros_user::police::{melange, Police, PETIT, TITRE, UI, UI_GRAS};
use ros_user::{self as sys, info, Event, EV_KEY, EV_MOUSE};

const ECRAN: u64 = 0;
const ENTREES: u64 = 1;
const INFOS: u64 = 2;
const ALIM: u64 = 3;
const PREMIERE_ZONE: u64 = 4;
const ZONES_APP: [u64; 5] = [PREMIERE_ZONE, PREMIERE_ZONE + 1, PREMIERE_ZONE + 2, 8, 9];
const NB_ZONES: usize = ZONES_APP.len();
/// Zone partagée où est composée l'image de l'écran (lue par le bureau à distance).
const ZONE_ECRAN: u64 = 7;
const EV_SOURIS_ABS: u32 = 3;

const MENU_H: i32 = 30;
/// Marge horizontale de la barre de menus : certains écrans rognent les bords.
const MARGE: i32 = 28;
const TITRE_H: i32 = 32;
const RAYON: i32 = 11;
const DOCK_ICONE: i32 = 54;
const DOCK_ESP: i32 = 14;
const NB_FEN: usize = NB_ZONES + 1;

// Palette « mode sombre »
const TITRE_ACTIF: u32 = 0x2C2C2E;
const TITRE_INACTIF: u32 = 0x222224;
const CORPS: u32 = 0x1C1C1E;
const TEXTE: u32 = 0xF2F2F7;
const TEXTE_INACTIF: u32 = 0x8E8E93;
const ROUGE: u32 = 0xFF5F57;
const ORANGE: u32 = 0xFEBC2E;
const VERT: u32 = 0x28C840;
const GRIS_BOUTON: u32 = 0x4A4A4E;

struct Zone {
    e: *mut Entete,
    px: *const u32,
    capacite: usize,
    image_vue: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Zone(usize),
    APropos,
}

#[derive(Clone, Copy)]
struct Fenetre {
    src: Source,
    x: i32,
    y: i32,
    visible: bool,
    /// Position et taille avant agrandissement (bouton vert), si agrandie.
    avant: Option<(i32, i32, i32, i32)>,
}

/// Icônes du Dock : (nom, action) ; action < NB_FEN = ouvrir la fenêtre, 99 = redémarrer.
const DOCK: [(&str, usize); 7] = [("Terminal", 0), ("Navigateur", 2), ("Système", 1), ("À propos de R OS", 3), ("Notes", 4), ("Calculatrice", 5), ("Redémarrer", 99)];
const MENUS: [(&str, usize); 6] = [("Terminal", 0), ("Navigateur", 2), ("Système", 1), ("À propos", 3), ("Notes", 4), ("Calculatrice", 5)];

struct Bureau {
    toile: Toile,
    fond: *const u32,
    flou: *const u32,
    ecran: *mut u8,
    pitch: usize,
    zones: [Option<Zone>; NB_ZONES],
    fen: [Fenetre; NB_FEN],
    ordre: [usize; NB_FEN],
    souris: (i32, i32),
    curseur_dessine: (i32, i32),
    curseur: [[u8; 24]; 28], // couverture : 0 rien, sinon (noir, blanc, ombre)
    boutons: u32,
    glisse: Option<(usize, i32, i32)>,
    survol_dock: Option<usize>,
    heure: [u8; 48],
    heure_len: usize,
    /// En-tête de la zone « écran » : compteur d'images (mot 3), nul si absente.
    entete_ecran: *mut u32,
}

fn dock_geom(w: i32, h: i32) -> (i32, i32, i32, i32) {
    let n = DOCK.len() as i32;
    let lw = n * DOCK_ICONE + (n + 1) * DOCK_ESP;
    let lh = DOCK_ICONE + 2 * 10;
    ((w - lw) / 2, h - lh - 10, lw, lh)
}

impl Bureau {
    // ---- géométrie et état -------------------------------------------------

    fn taille(&self, i: usize) -> Option<(i32, i32)> {
        match self.fen[i].src {
            Source::APropos => Some((440, 300)),
            Source::Zone(z) => {
                let zo = self.zones[z].as_ref()?;
                let e = unsafe { &*zo.e };
                if e.magic.load(Ordering::Acquire) != MAGIC {
                    return None;
                }
                let (w, h) = (e.largeur.load(Ordering::Relaxed) as usize, e.hauteur.load(Ordering::Relaxed) as usize);
                if w == 0 || h == 0 || w > 1920 || h > 1080 || w * h > zo.capacite.min(MAX_PIXELS) {
                    return None;
                }
                Some((w as i32, h as i32))
            }
        }
    }

    fn titre(&self, i: usize, out: &mut [u8; 64]) -> usize {
        let t: &str = match self.fen[i].src {
            Source::APropos => "À propos de R OS",
            Source::Zone(z) => match self.zones[z].as_ref() {
                Some(zo) => {
                    let e = unsafe { &*zo.e };
                    let n = (e.titre_len.load(Ordering::Relaxed) as usize).min(64);
                    core::str::from_utf8(&e.titre[..n]).unwrap_or("?")
                }
                None => "?",
            },
        };
        out[..t.len()].copy_from_slice(t.as_bytes());
        t.len()
    }

    fn cadre(&self, i: usize) -> Option<(i32, i32, i32, i32)> {
        let (w, h) = self.taille(i)?;
        let f = self.fen[i];
        Some((f.x, f.y, w, h + TITRE_H))
    }

    fn dedans(&self, i: usize, mx: i32, my: i32) -> bool {
        self.fen[i].visible
            && self.cadre(i).is_some_and(|(x, y, w, h)| mx >= x && mx < x + w && my >= y && my < y + h)
    }

    fn premier_plan(&mut self, i: usize) {
        let mut o = [0usize; NB_FEN];
        let mut n = 0;
        for &x in self.ordre.iter() {
            if x != i {
                o[n] = x;
                n += 1;
            }
        }
        o[NB_FEN - 1] = i;
        self.ordre = o;
        self.maj_focus();
    }

    fn actif(&self) -> Option<usize> {
        self.ordre.iter().rev().copied().find(|&i| self.fen[i].visible && self.taille(i).is_some())
    }

    fn maj_focus(&self) {
        let a = self.actif();
        for (i, f) in self.fen.iter().enumerate() {
            if let Source::Zone(z) = f.src {
                if let Some(zo) = self.zones[z].as_ref() {
                    unsafe { &*zo.e }.focus.store((a == Some(i)) as u32, Ordering::Relaxed);
                }
            }
        }
    }

    fn envoyer(&self, i: usize, ev: Event) {
        let Source::Zone(z) = self.fen[i].src else { return };
        let Some(zo) = self.zones[z].as_ref() else { return };
        let e = unsafe { &mut *zo.e };
        let t = e.ev_tete.load(Ordering::Relaxed);
        let q = e.ev_queue.load(Ordering::Acquire);
        if t.wrapping_sub(q) as usize >= EVENEMENTS {
            return;
        }
        e.evenements[t as usize % EVENEMENTS] = ev;
        e.ev_tete.store(t.wrapping_add(1), Ordering::Release);
    }

    fn rafraichir_heure(&mut self) {
        let mut buf = [0u8; 128];
        if let Ok(t) = sys::sys_info(INFOS, info::HEURE, &mut buf) {
            let n = t.len().min(48);
            self.heure[..n].copy_from_slice(&t[..n]);
            self.heure_len = n;
        }
    }

    fn nouvelles_images(&mut self) -> bool {
        let mut change = false;
        for zo in self.zones.iter_mut().flatten() {
            let im = unsafe { &*zo.e }.image.load(Ordering::Acquire);
            if im != zo.image_vue {
                zo.image_vue = im;
                change = true;
            }
        }
        change
    }

    /// Bouton vert : plein écran (entre la barre de menus et le Dock), ou retour.
    fn agrandir(&mut self, i: usize) {
        if !matches!(self.fen[i].src, Source::Zone(_)) {
            return;
        }
        let (sw, sh) = (self.toile.w, self.toile.h);
        let (cw, ch) = if let Some((x, y, w, h)) = self.fen[i].avant.take() {
            self.fen[i].x = x;
            self.fen[i].y = y;
            (w, h)
        } else {
            let Some((w, h)) = self.taille(i) else { return };
            self.fen[i].avant = Some((self.fen[i].x, self.fen[i].y, w, h));
            let (_, dock_y, _, _) = dock_geom(sw, sh);
            self.fen[i].x = 8;
            self.fen[i].y = MENU_H + 8;
            (sw - 16, dock_y - 12 - MENU_H - 8 - TITRE_H)
        };
        self.envoyer(i, Event { kind: EV_TAILLE, a: 0, dx: cw, dy: ch });
    }

    fn ouvrir(&mut self, action: usize) {
        if action == 99 {
            sys::reboot(ALIM);
        } else if action < NB_FEN {
            self.fen[action].visible = true;
            self.premier_plan(action);
        }
    }

    // ---- entrées ------------------------------------------------------------

    fn touche(&mut self, c: char) {
        if let Some(i) = self.actif() {
            self.envoyer(i, Event { kind: EV_KEY, a: c as u32, dx: 0, dy: 0 });
        }
    }

    /// Renvoie vrai si la scène (hors curseur) a changé.
    fn souris(&mut self, boutons: u32, dx: i32, dy: i32) -> bool {
        let molette = ((boutons >> 8) & 0xFF) as u8 as i8;
        let boutons = boutons & 0xFF;
        if molette != 0 {
            // La molette s'adresse à la fenêtre sous le curseur (comme sur Mac).
            let (mx, my) = self.souris;
            if let Some(i) = (0..NB_FEN).rev().map(|k| self.ordre[k]).find(|&i| self.dedans(i, mx, my)) {
                self.envoyer(i, Event { kind: EV_MOLETTE, a: 0, dx: 0, dy: -(molette as i32) });
            }
        }
        let (w, h) = (self.toile.w, self.toile.h);
        self.souris.0 = (self.souris.0 + dx * 2).clamp(0, w - 1);
        self.souris.1 = (self.souris.1 + dy * 2).clamp(0, h - 1);
        let (mx, my) = self.souris;
        let appui = boutons & 1 != 0 && self.boutons & 1 == 0;
        let relache = boutons & 1 == 0;
        self.boutons = boutons;

        // survol du Dock (infobulle)
        let (dx0, dy0, dw, dh) = dock_geom(w, h);
        let survol = if my >= dy0 && my < dy0 + dh && mx >= dx0 && mx < dx0 + dw {
            let k = (mx - dx0 - DOCK_ESP / 2) / (DOCK_ICONE + DOCK_ESP);
            (0..DOCK.len() as i32).contains(&k).then_some(k as usize)
        } else {
            None
        };
        let mut change = survol != self.survol_dock;
        self.survol_dock = survol;

        if let Some((i, ox, oy)) = self.glisse {
            if relache {
                self.glisse = None;
            } else {
                let fw = self.taille(i).map(|t| t.0).unwrap_or(200);
                self.fen[i].x = (mx - ox).clamp(-fw + 80, w - 80);
                self.fen[i].y = (my - oy).clamp(MENU_H, h - TITRE_H);
                return true;
            }
            return change;
        }
        if !appui {
            return change;
        }
        change = true;
        if let Some(k) = survol {
            self.ouvrir(DOCK[k].1);
            return true;
        }
        if my < MENU_H {
            let mut x = MARGE + 106;
            for &(nom, action) in MENUS.iter() {
                let lw = UI.largeur(nom);
                if mx >= x - 8 && mx < x + lw + 8 {
                    self.ouvrir(action);
                }
                x += lw + 22;
            }
            return true;
        }
        for k in (0..NB_FEN).rev() {
            let i = self.ordre[k];
            if !self.dedans(i, mx, my) {
                continue;
            }
            self.premier_plan(i);
            let (x, y, _, _) = self.cadre(i).unwrap();
            if my < y + TITRE_H {
                // boutons de fenêtre (cercles de 12 px)
                let fw = self.cadre(i).unwrap().2;
                let bouton = (0..3).find(|&b| {
                    let (cx, cy) = (x + fw - 20 - b * 20, y + TITRE_H / 2);
                    (mx - cx).pow(2) + (my - cy).pow(2) <= 64
                });
                match bouton {
                    // Rouge : fermer (l'application se termine, relancée à neuf).
                    Some(0) => {
                        self.envoyer(i, Event { kind: EV_FERMER, a: 0, dx: 0, dy: 0 });
                        self.fen[i].visible = false;
                        self.fen[i].avant = None;
                        self.maj_focus();
                    }
                    // Orange : réduire dans le Dock (contenu conservé).
                    Some(1) => {
                        self.fen[i].visible = false;
                        self.maj_focus();
                    }
                    Some(_) => self.agrandir(i),
                    None => self.glisse = Some((i, mx - x, my - y)),
                }
            } else {
                self.envoyer(i, Event { kind: EV_CLIC, a: boutons, dx: mx - x, dy: my - y - TITRE_H });
            }
            return true;
        }
        change
    }

    // ---- dessin -------------------------------------------------------------

    fn dessiner_fenetre(&mut self, i: usize, active: bool) {
        if !self.fen[i].visible {
            return;
        }
        let Some((x, y, w, h)) = self.cadre(i) else { return };
        let mut tb = [0u8; 64];
        let tl = self.titre(i, &mut tb);
        let titre = core::str::from_utf8(&tb[..tl]).unwrap_or("?");
        let t = &mut self.toile;
        t.ombre(x, y, w, h, 26, if active { 255 } else { 170 });
        // cadre complet arrondi, puis barre de titre (coins du haut)
        t.rect_arrondi(x, y, w, h, RAYON, CORPS, 255);
        t.rect_arrondi(x, y, w, TITRE_H + RAYON, RAYON, if active { TITRE_ACTIF } else { TITRE_INACTIF }, 255);
        t.rect_alpha(x, y + TITRE_H - 1, w, 1, 0x000000, 140);
        t.rect_alpha(x + RAYON, y, w - 2 * RAYON, 1, 0xFFFFFF, 22); // reflet en haut
        // Boutons à droite : vert, orange, rouge (fermer tout à droite).
        for b in 0..3 {
            let c = if active { [ROUGE, ORANGE, VERT][b as usize] } else { GRIS_BOUTON };
            t.disque(x + w - 26 - b * 20, y + TITRE_H / 2 - 6, 12, c);
        }
        let lw = UI_GRAS.largeur(titre).min(w - 120);
        t.ecrire(x + (w - lw) / 2, y + 21, titre, if active { TEXTE } else { TEXTE_INACTIF }, &UI_GRAS, w - 120);

        let (bx, by, bw, bh) = (x, y + TITRE_H, w, h - TITRE_H);
        match self.fen[i].src {
            Source::APropos => {
                let cx = bx + bw / 2;
                t.rect_arrondi(cx - 36, by + 22, 72, 72, 18, 0x5E5CE6, 255);
                t.rect_alpha(cx - 36 + 18, by + 22, 36, 1, 0xFFFFFF, 60);
                let rw = TITRE.largeur("R");
                t.ecrire(cx - rw / 2, by + 68, "R", 0xFFFFFF, &TITRE, 60);
                let l = TITRE.largeur("R OS");
                t.ecrire(cx - l / 2, by + 132, "R OS", TEXTE, &TITRE, bw);
                for (k, (s, p, c)) in [
                    ("Version 0.1.0 — noyau Rcore", &UI as &Police, TEXTE_INACTIF),
                    ("Écrit de zéro en Rust, pour x86_64 (UEFI).", &UI, TEXTE),
                    ("Chaque fenêtre est un programme isolé.", &PETIT, TEXTE_INACTIF),
                    ("Il ne voit ni l'écran ni les autres fenêtres.", &PETIT, TEXTE_INACTIF),
                ]
                .iter()
                .enumerate()
                {
                    let lw = p.largeur(s);
                    t.ecrire(cx - lw / 2, by + 164 + k as i32 * 24, s, *c, p, bw - 20);
                }
            }
            Source::Zone(z) => {
                let Some(zo) = self.zones[z].as_ref() else { return };
                let (sw, sh) = (t.w, t.h);
                let x0 = bx.max(0);
                let x1 = (bx + bw).min(sw);
                if x1 <= x0 {
                    return;
                }
                for row in 0..bh {
                    let sy = by + row;
                    if sy < 0 || sy >= sh {
                        continue;
                    }
                    // Coins du bas arrondis : les dernières lignes sont recopiées avec un masque.
                    let dy = row - (bh - RAYON);
                    if dy >= 0 {
                        for col in (x0 - bx)..(x1 - bx) {
                            let dx = if col < RAYON { RAYON - 1 - col } else if col >= bw - RAYON { col - (bw - RAYON) } else { -1 };
                            let cov = if dx < 0 { 255 } else { couverture(dx, dy, RAYON) };
                            if cov > 0 {
                                let s = unsafe { *zo.px.add((row * bw + col) as usize) };
                                t.point(bx + col, sy, s, cov);
                            }
                        }
                        continue;
                    }
                    unsafe {
                        copie32(t.px.add((sy * sw + x0) as usize), zo.px.add((row * bw + (x0 - bx)) as usize), (x1 - x0) as usize);
                    }
                }
            }
        }
    }

    fn dessiner_menu(&mut self) {
        let w = self.toile.w;
        self.toile.flou_depuis(self.flou, 0, 0, w, MENU_H, 0);
        self.toile.rect_alpha(0, 0, w, MENU_H, 0x1E1E20, 150);
        self.toile.rect_alpha(0, MENU_H - 1, w, 1, 0x000000, 90);
        // logo
        self.toile.rect_arrondi(MARGE, 6, 18, 18, 5, 0x5E5CE6, 255);
        let rw = UI_GRAS.largeur("R");
        self.toile.ecrire(MARGE + 9 - rw / 2, 20, "R", 0xFFFFFF, &UI_GRAS, 20);
        self.toile.ecrire(MARGE + 28, 20, "R OS", TEXTE, &UI_GRAS, 80);
        let mut x = MARGE + 106;
        for &(nom, _) in MENUS.iter() {
            x += self.toile.ecrire(x, 20, nom, TEXTE, &UI, 200) + 22;
        }
        let mut hb = [0u8; 48];
        hb[..self.heure_len].copy_from_slice(&self.heure[..self.heure_len]);
        let s = core::str::from_utf8(&hb[..self.heure_len]).unwrap_or("");
        let hw = UI.largeur(s);
        self.toile.ecrire(w - hw - MARGE, 20, s, TEXTE, &UI, 300);
    }

    fn dessiner_dock(&mut self) {
        let (w, h) = (self.toile.w, self.toile.h);
        let (x, y, lw, lh) = dock_geom(w, h);
        self.toile.ombre(x, y, lw, lh, 16, 120);
        // fond flouté + voile clair, coins arrondis
        let mut tmp = Toile { px: self.toile.px, w, h };
        for yy in 0..lh {
            for xx in 0..lw {
                let dxc = if xx < 20 { 19 - xx } else if xx >= lw - 20 { xx - (lw - 20) } else { -1 };
                let dyc = if yy < 20 { 19 - yy } else if yy >= lh - 20 { yy - (lh - 20) } else { -1 };
                let cov = if dxc < 0 || dyc < 0 { 255 } else { couverture(dxc, dyc, 20) };
                if cov == 0 {
                    continue;
                }
                let (px, py) = (x + xx, y + yy);
                if px < 0 || py < 0 || px >= w || py >= h {
                    continue;
                }
                let f = unsafe { *self.flou.add((py * w + px) as usize) };
                let v = melange(f, 0xFFFFFF, 46);
                tmp.point(px, py, v, cov);
            }
        }
        self.toile.rect_alpha(x + 20, y, lw - 40, 1, 0xFFFFFF, 70);
        for (k, &(_, action)) in DOCK.iter().enumerate() {
            let ix = x + DOCK_ESP + k as i32 * (DOCK_ICONE + DOCK_ESP);
            let iy = y + 10;
            self.icone(action, ix, iy);
            if action < NB_FEN && self.fen[action].visible {
                self.toile.disque(ix + DOCK_ICONE / 2 - 2, y + lh - 6, 4, 0xF2F2F7);
            }
        }
        if let Some(k) = self.survol_dock {
            let nom = DOCK[k].0;
            let tw = UI.largeur(nom) + 24;
            let ix = x + DOCK_ESP + k as i32 * (DOCK_ICONE + DOCK_ESP) + DOCK_ICONE / 2;
            let (bx, by) = (ix - tw / 2, y - 40);
            self.toile.ombre(bx, by, tw, 28, 10, 120);
            self.toile.rect_arrondi(bx, by, tw, 28, 8, 0x2C2C2E, 245);
            self.toile.ecrire(bx + 12, by + 19, nom, TEXTE, &UI, tw);
        }
    }

    /// Icônes dessinées (pas d'image) : carré arrondi dégradé + symbole.
    fn icone(&mut self, action: usize, x: i32, y: i32) {
        let s = DOCK_ICONE;
        let (haut, bas) = match action {
            0 => (0x3A3A3C, 0x1C1C1E),
            1 => (0x0A84FF, 0x5E5CE6),
            2 => (0x64D2FF, 0x0A84FF),
            3 => (0xBF5AF2, 0x5E5CE6),
            4 => (0xFFCC00, 0xC77900),
            5 => (0x30D158, 0x248A3D),
            _ => (0xFF6961, 0xFF375F),
        };
        let t = &mut self.toile;
        for row in 0..s {
            let c = melange(haut, bas, (row * 255 / s) as u32);
            let dyc = if row < 13 { 12 - row } else if row >= s - 13 { row - (s - 13) } else { -1 };
            for col in 0..s {
                let dxc = if col < 13 { 12 - col } else if col >= s - 13 { col - (s - 13) } else { -1 };
                let cov = if dxc < 0 || dyc < 0 { 255 } else { couverture(dxc, dyc, 13) };
                if cov > 0 {
                    t.point(x + col, y + row, c, cov);
                }
            }
        }
        t.rect_alpha(x + 13, y + 1, s - 26, 1, 0xFFFFFF, 80);
        match action {
            0 => {
                t.ecrire(x + 10, y + 34, ">_", 0x30D158, &ros_user::police::MONO, 40);
            }
            2 => {
                // globe : cercle, équateur, méridiens
                let (cx, cy, r) = (x + s / 2, y + s / 2, 17);
                for a in 0..360 {
                    let (sn, cs) = sincos(a);
                    t.point(cx + r * sn / 1024, cy - r * cs / 1024, 0xFFFFFF, 255);
                    t.point(cx + (r / 2) * sn / 1024, cy - r * cs / 1024, 0xFFFFFF, 200);
                }
                t.rect_alpha(cx - r, cy, 2 * r, 2, 0xFFFFFF, 220);
                t.rect_alpha(cx - 1, cy - r, 2, 2 * r, 0xFFFFFF, 220);
                t.rect_alpha(cx - r + 4, cy - 9, 2 * r - 8, 1, 0xFFFFFF, 170);
                t.rect_alpha(cx - r + 4, cy + 9, 2 * r - 8, 1, 0xFFFFFF, 170);
            }
            1 => {
                for (b, hh) in [18, 30, 24, 36].iter().enumerate() {
                    t.rect_arrondi(x + 11 + b as i32 * 9, y + s - 10 - hh, 6, *hh, 3, 0xFFFFFF, 235);
                }
            }
            3 => {
                let rw = TITRE.largeur("R");
                t.ecrire(x + (s - rw) / 2, y + 36, "R", 0xFFFFFF, &TITRE, 40);
            }
            4 => {
                t.rect_arrondi(x + 14, y + 9, 26, 36, 4, 0xFFFAE9, 255);
                for dy in [11, 17, 23] {
                    t.rect(x + 19, y + 9 + dy, 16, 2, 0x97651F);
                }
            }
            5 => {
                t.rect_arrondi(x + 12, y + 10, 30, 34, 6, 0x1C1C1E, 230);
                t.ecrire(x + 16, y + 24, "12", 0xFFFFFF, &PETIT, 24);
                t.ecrire(x + 18, y + 40, "+%", 0xFF9F0A, &PETIT, 24);
            }
            _ => {
                // symbole « marche/arrêt » : anneau ouvert + trait
                let (cx, cy, r) = (x + s / 2, y + s / 2 + 2, 13);
                for a in 0..360 {
                    if (300..=360).contains(&a) || a <= 60 {
                        continue; // ouverture en haut
                    }
                    let (sn, cs) = sincos(a);
                    for e in 0..3 {
                        let rr = r * 16 - 16 + e * 16;
                        t.point(cx + (rr * sn / 1024) / 16, cy - (rr * cs / 1024) / 16, 0xFFFFFF, 230);
                    }
                }
                t.rect_arrondi(cx - 2, cy - r - 3, 4, 15, 2, 0xFFFFFF, 240);
            }
        }
    }

    fn composer(&mut self) {
        let (w, h) = (self.toile.w, self.toile.h);
        unsafe { copie32(self.toile.px, self.fond, (w * h) as usize) };
        let actif = self.actif();
        for k in 0..NB_FEN {
            let i = self.ordre[k];
            self.dessiner_fenetre(i, Some(i) == actif);
        }
        self.dessiner_menu();
        self.dessiner_dock();
    }

    fn afficher(&self, x: i32, y: i32, w: i32, h: i32) {
        let (sw, sh) = (self.toile.w, self.toile.h);
        let (x0, y0, x1, y1) = (x.max(0), y.max(0), (x + w).min(sw), (y + h).min(sh));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for yy in y0..y1 {
            unsafe {
                copie32(
                    (self.ecran.add(yy as usize * self.pitch) as *mut u32).add(x0 as usize),
                    self.toile.px.add((yy * sw + x0) as usize),
                    (x1 - x0) as usize,
                );
            }
        }
    }

    /// Curseur lissé : composé dans un petit tampon à partir de la scène, puis
    /// copié à l'écran (on ne relit jamais l'écran, lent en write-combining).
    fn curseur(&mut self) {
        let (mx, my) = self.souris;
        let (sw, sh) = (self.toile.w, self.toile.h);
        for (y, ligne) in self.curseur.iter().enumerate() {
            let py = my + y as i32 - 1;
            if py < 0 || py >= sh {
                continue;
            }
            let mut tmp = [0u32; 24];
            let n = 24.min(sw - mx + 1).max(0) as usize;
            for x in 0..n {
                let px = mx + x as i32 - 1;
                if px < 0 {
                    continue;
                }
                let mut c = unsafe { *self.toile.px.add((py * sw + px) as usize) };
                let v = ligne[x];
                // v : bits 0-1 ombre (0-3), bits 2-4 blanc (0-7), bits 5-7 noir (0-7)
                let (ombre, blanc, noir) = ((v & 3) as u32, ((v >> 2) & 7) as u32, (v >> 5) as u32);
                c = melange(c, 0x000000, ombre * 30);
                c = melange(c, 0xFFFFFF, blanc * 255 / 7);
                c = melange(c, 0x000000, noir * 255 / 7);
                tmp[x] = c;
            }
            let x0 = (mx - 1).max(0);
            let k0 = (x0 - (mx - 1)) as usize;
            if n > k0 {
                unsafe {
                    copie32(
                        (self.ecran.add(py as usize * self.pitch) as *mut u32).add(x0 as usize),
                        tmp.as_ptr().add(k0),
                        n - k0,
                    );
                }
            }
        }
        self.curseur_dessine = self.souris;
    }

    fn deplacer_curseur(&mut self) {
        let (ox, oy) = self.curseur_dessine;
        self.afficher(ox - 1, oy - 1, 24, 28);
        self.curseur();
    }

    fn tout_afficher(&mut self) {
        self.composer();
        if !self.entete_ecran.is_null() {
            // Copie pour le bureau à distance. Compteur impair pendant la copie :
            // le lecteur ne prend jamais une image à moitié écrite.
            unsafe {
                let c = self.entete_ecran.add(3);
                let v = c.read_volatile();
                c.write_volatile(v | 1);
                core::sync::atomic::fence(Ordering::SeqCst);
                copie32((self.entete_ecran as *mut u8).add(4096) as *mut u32, self.toile.px, (self.toile.w * self.toile.h) as usize);
                core::sync::atomic::fence(Ordering::SeqCst);
                c.write_volatile((v | 1).wrapping_add(1));
            }
        }
        self.afficher(0, 0, self.toile.w, self.toile.h);
        self.curseur();
    }
}

/// Couverture d'un pixel de coin arrondi (voir dessin.rs).
fn couverture(dx: i32, dy: i32, r: i32) -> u32 {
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

/// Sinus/cosinus entiers (×1024) d'un angle en degrés.
fn sincos(deg: i32) -> (i32, i32) {
    // table de sinus pour 0..=90 (×1024)
    const S: [i32; 91] = [
        0, 18, 36, 54, 71, 89, 107, 125, 143, 160, 178, 195, 213, 230, 248, 265, 282, 299, 316, 333, 350, 367, 384, 400,
        416, 433, 449, 465, 481, 496, 512, 527, 543, 558, 573, 587, 602, 616, 630, 644, 658, 672, 685, 698, 711, 724, 737,
        749, 761, 773, 784, 796, 807, 818, 828, 839, 849, 859, 868, 878, 887, 896, 904, 912, 920, 928, 935, 943, 949, 956,
        962, 968, 974, 979, 984, 989, 994, 998, 1002, 1005, 1008, 1011, 1014, 1016, 1018, 1020, 1022, 1023, 1023, 1024,
        1024,
    ];
    let d = deg.rem_euclid(360);
    let sin = |a: i32| -> i32 {
        match a {
            0..=90 => S[a as usize],
            91..=180 => S[(180 - a) as usize],
            181..=270 => -S[(a - 180) as usize],
            _ => -S[(360 - a) as usize],
        }
    };
    (sin(d), sin((d + 90) % 360))
}

/// Curseur flèche lissé, calculé une fois (sur-échantillonnage 4×4 d'un polygone).
fn calculer_curseur() -> [[u8; 24]; 28] {
    // Polygone de la flèche (unités : 1/4 de pixel), sens horaire.
    const P: [(i32, i32); 7] = [(4, 4), (4, 72), (20, 56), (32, 84), (44, 79), (32, 52), (54, 52)];
    let dedans = |x: i32, y: i32, marge: i32| -> bool {
        // test par croisements, polygone grossi de `marge` (approximation par voisinage)
        let mut c = false;
        for i in 0..P.len() {
            let (xi, yi) = P[i];
            let (xj, yj) = P[(i + P.len() - 1) % P.len()];
            if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
                c = !c;
            }
        }
        if c || marge == 0 {
            return c;
        }
        false
    };
    let mut img = [[0u8; 24]; 28];
    for y in 0..28 {
        for x in 0..24 {
            let (mut noir, mut blanc, mut ombre) = (0, 0, 0);
            for sy in 0..4 {
                for sx in 0..4 {
                    let (px, py) = ((x * 4 + sx) as i32, (y * 4 + sy) as i32);
                    let int = dedans(px, py, 0);
                    // contour blanc : point à moins de ~1,5 px du polygone
                    let pres = (-6..=6).step_by(3).any(|ox| (-6..=6).step_by(3).any(|oy| dedans(px + ox, py + oy, 0)));
                    if int {
                        // le noir est le polygone rétréci : son intérieur à 1,25 px des bords
                        let profond = [(-5, 0), (5, 0), (0, -5), (0, 5)].iter().all(|&(ox, oy)| dedans(px + ox, py + oy, 0));
                        if profond {
                            noir += 1;
                        } else {
                            blanc += 1;
                        }
                    } else if pres {
                        blanc += 1;
                    }
                    if dedans(px - 4, py - 6, 0) {
                        ombre += 1;
                    }
                }
            }
            let n = (noir * 7 / 16) as u8;
            let b = ((noir + blanc).min(16) * 7 / 16) as u8;
            let o = (ombre * 3 / 16) as u8;
            img[y as usize][x as usize] = (n << 5) | (b << 2) | o;
        }
    }
    img
}

/// Fond d'écran : halos colorés sur fond bleu nuit, tramé (pas de bandes).
fn peindre_fond(px: *mut u32, w: i32, h: i32) {
    const BAYER: [[i32; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    // (centre x, centre y en ‰ de l'écran, rayon ‰, couleur r g b)
    const HALOS: [(i32, i32, i32, i32, i32, i32); 4] = [
        (180, 220, 650, 94, 92, 230),  // indigo
        (850, 180, 520, 191, 90, 242), // violet
        (780, 900, 620, 255, 100, 130), // rose
        (120, 950, 480, 10, 132, 255), // bleu
    ];
    let base = (16i32, 18i32, 40i32);
    for y in 0..h {
        for x in 0..w {
            // couleurs en 1/16 de niveau
            let (mut r, mut g, mut b) = (base.0 * 16, base.1 * 16, base.2 * 16);
            for &(cx, cy, rr, hr, hg, hb) in HALOS.iter() {
                let (dx, dy) = ((x * 1000 / w - cx) as i64, (y * 1000 / h - cy) as i64);
                let d2 = (dx * dx + dy * dy) as i64;
                let r2 = (rr * rr) as i64;
                if d2 < r2 {
                    let t = (r2 - d2) * 256 / r2; // 0..256
                    let f = (t * t / 256) as i32 * 70 / 100; // atténuation douce
                    r += (hr * 16 - r) * f / 256 / 2;
                    g += (hg * 16 - g) * f / 256 / 2;
                    b += (hb * 16 - b) * f / 256 / 2;
                }
            }
            let dith = BAYER[(y & 3) as usize][(x & 3) as usize];
            let q = |v: i32| ((v + dith) / 16).clamp(0, 255) as u32;
            unsafe { *px.add((y * w + x) as usize) = (q(r) << 16) | (q(g) << 8) | q(b) };
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let Ok((ecran, fi)) = sys::fb_map(ECRAN) else { sys::exit(1) };
    if fi.bpp != 32 {
        sys::exit(2);
    }
    let (w, h) = (fi.width as i32, fi.height as i32);
    let taille = (w * h) as usize * 4;
    // Image composée : dans la zone partagée si elle est assez grande (bureau à
    // distance), sinon en mémoire privée.
    let mut entete_ecran: *mut u32 = core::ptr::null_mut();
    if let Some((base, sz)) = projeter(ZONE_ECRAN) {
        if sz >= 4096 + taille {
            entete_ecran = base as *mut u32;
            unsafe {
                entete_ecran.add(1).write_volatile(w as u32);
                entete_ecran.add(2).write_volatile(h as u32);
                entete_ecran.write_volatile(0x434E_5652); // « RVNC »
            }
        }
    }
    let arriere = sys::mem_alloc(taille);
    let (Some(arriere), Some(fond), Some(flou)) = (arriere, sys::mem_alloc(taille), sys::mem_alloc(taille)) else {
        sys::exit(3)
    };
    peindre_fond(fond as *mut u32, w, h);
    // Version floutée du fond pour la barre de menus et le Dock (« vibrance »).
    {
        let mut tf = Toile { px: flou as *mut u32, w, h };
        let (dx, dy, dw, dh) = dock_geom(w, h);
        tf.flou_depuis(fond as *const u32, 0, 0, w, MENU_H + 20, 14);
        tf.flou_depuis(fond as *const u32, dx - 30, dy - 30, dw + 60, dh + 60, 14);
    }

    let mut zones: [Option<Zone>; NB_ZONES] = [const { None }; NB_ZONES];
    for (z, cap) in zones.iter_mut().zip(ZONES_APP) {
        if let Some((base, sz)) = projeter(cap) {
            *z = Some(Zone { e: base as *mut Entete, px: unsafe { base.add(4096) } as *const u32, capacite: (sz - 4096) / 4, image_vue: 0 });
        }
    }

    let mut b = Bureau {
        toile: Toile { px: arriere as *mut u32, w, h },
        fond: fond as *const u32,
        flou: flou as *const u32,
        ecran,
        pitch: fi.pitch as usize,
        zones,
        fen: [
            Fenetre { src: Source::Zone(0), x: (w / 2 - 520).max(20), y: 80, visible: true, avant: None },
            Fenetre { src: Source::Zone(1), x: (w - 720).max(120), y: 70, visible: true, avant: None },
            Fenetre { src: Source::Zone(2), x: (w / 2 - 400).max(40), y: 60, visible: false, avant: None },
            Fenetre { src: Source::APropos, x: (w / 2 + 120).min(w - 460), y: 70, visible: false, avant: None },
            Fenetre { src: Source::Zone(3), x: (w / 2 - 340).max(20), y: 96, visible: false, avant: None },
            Fenetre { src: Source::Zone(4), x: (w / 2 + 80).max(40), y: 120, visible: false, avant: None },
        ],
        ordre: [5, 4, 3, 1, 0, 2],
        souris: (w / 2, h / 2),
        curseur_dessine: (w / 2, h / 2),
        curseur: calculer_curseur(),
        boutons: 0,
        glisse: None,
        survol_dock: None,
        heure: [0; 48],
        heure_len: 0,
        entete_ecran,
    };
    b.maj_focus();
    b.rafraichir_heure();
    b.tout_afficher();

    let tsc = || {
        let (lo, hi): (u32, u32);
        unsafe { core::arch::asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack)) };
        ((hi as u64) << 32) | lo as u64
    };
    let mut derniere = tsc();
    let mut ev = [Event::default(); 64];
    loop {
        let n = sys::input_read(ENTREES, &mut ev, 16);
        let mut scene = false;
        let mut curseur = false;
        for e in &ev[..n] {
            match e.kind {
                EV_KEY => {
                    if let Some(c) = char::from_u32(e.a) {
                        b.touche(c);
                    }
                }
                EV_MOUSE => {
                    scene |= b.souris(e.a, e.dx, e.dy);
                    curseur = true;
                }
                EV_SOURIS_ABS => {
                    // bureau à distance : position absolue
                    b.souris = (e.dx.clamp(0, b.toile.w - 1), e.dy.clamp(0, b.toile.h - 1));
                    scene |= b.souris(e.a, 0, 0);
                    curseur = true;
                }
                _ => {}
            }
        }
        if tsc() - derniere > 17_000_000_000 {
            // ~10 s : l'heure n'affiche que les minutes
            b.rafraichir_heure();
            derniere = tsc();
            scene = true;
        }
        if b.nouvelles_images() {
            scene = true;
        }
        if scene {
            b.tout_afficher();
        } else if curseur {
            b.deplacer_curseur();
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    sys::exit(101)
}
