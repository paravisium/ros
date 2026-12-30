//! Éditeur de texte UTF-8. Poignées : 0 = fenêtre, 1 = fichiers RFS.

#![no_std]
#![no_main]

use core::fmt::Write;
use ros_user::cmd::Tampon;
use ros_user::fenetre::{EV_CLIC, EV_MOLETTE, EV_TAILLE, Fenetre};
use ros_user::police::{MONO13, PETIT, UI, UI_GRAS};
use ros_user::{self as sys, EV_KEY};

const FICHIERS: u64 = 1;
const LIMITE: usize = 64 * 1024;
const NOM_MAX: usize = 40;
const LISTE_L: i32 = 168;
const HAUT_BARRE: i32 = 42;
const HAUT_TEXTE: i32 = 50;
const LIGNE: i32 = 20;
const MARGE: i32 = 10;
const FOND: u32 = 0x1C1C1E;
const BARRE: u32 = 0x2C2C2E;
const CHAMP: u32 = 0x3A3A3C;
const TEXTE: u32 = 0xF2F2F7;
const DOUX: u32 = 0xB0B0B6;
const ACCENT: u32 = 0x64D2FF;
const SEL: u32 = 0x3D4F61;

struct Notes {
    f: Fenetre,
    donnees: &'static mut [u8],
    lecture: &'static mut [u8],
    liste: [u8; 3000],
    liste_n: usize,
    len: usize,
    curseur: usize,
    ligne_vue: usize,
    colonne_vue: usize,
    nom: [u8; NOM_MAX],
    nom_len: usize,
    ouvert: [u8; NOM_MAX],
    ouvert_len: usize,
    saisie_nom: bool,
    nom_selectionne: bool,
    recherche: bool,
    motif: [u8; 40],
    motif_len: usize,
    wrap: bool,
    nums: bool,
    modifie: bool,
    confirmer: bool,
    etat: &'static str,
    annuler: &'static mut [u8],
    annuler_len: usize,
    annuler_curseur: usize,
    peut_annuler: bool,
    retablir: &'static mut [u8],
    retablir_len: usize,
    retablir_curseur: usize,
    peut_retablir: bool,
}

fn octet(s: &str, colonne: usize) -> usize {
    s.char_indices().nth(colonne).map_or(s.len(), |(i, _)| i)
}

fn texte_saisi(c: char) -> bool {
    !c.is_control() && !('\u{E000}'..='\u{F8FF}').contains(&c)
}

impl Notes {
    fn texte(&self) -> &str {
        core::str::from_utf8(&self.donnees[..self.len]).unwrap()
    }

    fn rafraichir_liste(&mut self) {
        match sys::fs_list(FICHIERS, &mut self.liste) {
            Ok(d) => self.liste_n = d.len(),
            Err(_) => self.liste_n = 0,
        }
    }

    fn nom_liste(l: &str) -> Option<&str> {
        let l = l.trim();
        if l.is_empty() || l.contains("fichier(s)") || l.starts_with("(aucun") {
            return None;
        }
        l.split_whitespace().next()
    }

    fn fichiers(&self) -> impl Iterator<Item = &str> {
        core::str::from_utf8(&self.liste[..self.liste_n]).unwrap_or("").lines().filter_map(Self::nom_liste)
    }

    fn charger_nom(&mut self, nom: &str, forcer: bool) {
        if self.modifie && !forcer {
            self.confirmer = true;
            self.etat = "Document modifié : recliquez pour abandonner, ou enregistrez.";
            return;
        }
        self.confirmer = false;
        let n = nom.len().min(NOM_MAX);
        self.nom[..n].copy_from_slice(&nom.as_bytes()[..n]);
        self.nom_len = n;
        self.ouvrir();
    }

    fn ouvrir(&mut self) {
        let nom = core::str::from_utf8(&self.nom[..self.nom_len]).unwrap();
        if nom.is_empty() || nom.contains([' ', '/']) {
            self.etat = "Saisissez un nom sans espace ni barre oblique.";
            return;
        }
        let (len, etat) = match sys::fs_read(FICHIERS, nom, self.lecture) {
            Ok(d) if d.len() > LIMITE => {
                self.etat = "Fichier trop grand pour Notes (64 Kio maximum).";
                return;
            }
            Ok(d) if core::str::from_utf8(d).is_ok_and(|s| {
                s.chars().all(|c| !c.is_control() || matches!(c, '\t' | '\r' | '\n'))
            }) => {
                self.donnees[..d.len()].copy_from_slice(d);
                (d.len(), "Document ouvert.")
            }
            Ok(_) => {
                self.etat = "Ce fichier ne contient pas de texte UTF-8 valide.";
                return;
            }
            Err(sys::ERR_FICHIER_ABSENT) => (0, "Nouveau document. Enregistrez-le pour créer le fichier."),
            Err(_) => {
                self.etat = "Lecture impossible. Vérifiez que le disque RFS est disponible.";
                return;
            }
        };
        self.ouvert = self.nom;
        self.ouvert_len = self.nom_len;
        self.len = len;
        self.curseur = 0;
        self.ligne_vue = 0;
        self.colonne_vue = 0;
        self.saisie_nom = false;
        self.modifie = false;
        self.peut_annuler = false;
        self.peut_retablir = false;
        self.etat = etat;
        self.rafraichir_liste();
    }

    fn nouveau(&mut self) {
        if self.modifie && !self.confirmer {
            self.confirmer = true;
            self.etat = "Document modifié : recliquez Nouveau pour abandonner.";
            return;
        }
        self.nom[..9].copy_from_slice(b"notes.txt");
        self.nom_len = 9;
        self.ouvert_len = 0;
        self.len = 0;
        self.curseur = 0;
        self.modifie = false;
        self.confirmer = false;
        self.peut_annuler = false;
        self.peut_retablir = false;
        self.saisie_nom = true;
        self.nom_selectionne = true;
        self.etat = "Nouveau document : choisissez un nom puis Ouvrir.";
    }

    fn memoriser(&mut self) {
        self.annuler[..self.len].copy_from_slice(&self.donnees[..self.len]);
        self.annuler_len = self.len;
        self.annuler_curseur = self.curseur;
        self.peut_annuler = true;
        self.peut_retablir = false;
    }

    fn defaire(&mut self) {
        if !self.peut_annuler || self.ouvert_len == 0 {
            self.etat = "Rien à annuler.";
            return;
        }
        self.retablir[..self.len].copy_from_slice(&self.donnees[..self.len]);
        self.retablir_len = self.len;
        self.retablir_curseur = self.curseur;
        self.peut_retablir = true;
        self.donnees[..self.annuler_len].copy_from_slice(&self.annuler[..self.annuler_len]);
        self.len = self.annuler_len;
        self.curseur = self.annuler_curseur.min(self.len);
        self.peut_annuler = false;
        self.modifie = true;
        self.etat = "Modification annulée.";
        self.suivre_curseur();
    }

    fn refaire(&mut self) {
        if !self.peut_retablir || self.ouvert_len == 0 {
            self.etat = "Rien à rétablir.";
            return;
        }
        self.annuler[..self.len].copy_from_slice(&self.donnees[..self.len]);
        self.annuler_len = self.len;
        self.annuler_curseur = self.curseur;
        self.peut_annuler = true;
        self.donnees[..self.retablir_len].copy_from_slice(&self.retablir[..self.retablir_len]);
        self.len = self.retablir_len;
        self.curseur = self.retablir_curseur.min(self.len);
        self.peut_retablir = false;
        self.modifie = true;
        self.etat = "Modification rétablie.";
        self.suivre_curseur();
    }

    fn enregistrer(&mut self) {
        if self.ouvert_len == 0 {
            if self.nom_len == 0 {
                self.etat = "Ouvrez d’abord un document en saisissant son nom.";
                return;
            }
            self.ouvert = self.nom;
            self.ouvert_len = self.nom_len;
        }
        let nom = core::str::from_utf8(&self.ouvert[..self.ouvert_len]).unwrap();
        if sys::fs_write(FICHIERS, nom, &self.donnees[..self.len]) < 0 {
            self.etat = "Enregistrement impossible. Le texte reste ouvert.";
            return;
        }
        self.modifie = false;
        self.confirmer = false;
        self.etat = "Document enregistré.";
        self.rafraichir_liste();
    }

    fn supprimer(&mut self) {
        if self.ouvert_len == 0 {
            self.etat = "Aucun fichier ouvert.";
            return;
        }
        if !self.confirmer {
            self.confirmer = true;
            self.etat = "Recliquez Supprimer pour effacer le fichier.";
            return;
        }
        let nom = core::str::from_utf8(&self.ouvert[..self.ouvert_len]).unwrap();
        if sys::fs_delete(FICHIERS, nom) < 0 {
            self.etat = "Suppression impossible.";
            self.confirmer = false;
            return;
        }
        self.len = 0;
        self.curseur = 0;
        self.ouvert_len = 0;
        self.modifie = false;
        self.confirmer = false;
        self.etat = "Fichier supprimé.";
        self.rafraichir_liste();
    }

    fn chercher(&mut self) {
        if self.motif_len == 0 || self.len == 0 {
            return;
        }
        let motif = core::str::from_utf8(&self.motif[..self.motif_len]).unwrap();
        let texte = self.texte();
        let depuis = (self.curseur + 1).min(self.len);
        let trouve = texte[depuis..].find(motif).map(|i| depuis + i).or_else(|| texte.find(motif));
        if let Some(i) = trouve {
            self.curseur = i;
            self.suivre_curseur();
            self.etat = "Occurrence suivante.";
        } else {
            self.etat = "Aucune occurrence.";
        }
    }

    fn place(&self) -> (usize, usize, usize) {
        let avant = &self.texte()[..self.curseur];
        let debut = avant.rfind('\n').map_or(0, |i| i + 1);
        (avant.bytes().filter(|&b| b == b'\n').count(), avant[debut..].chars().count(), debut)
    }

    fn gouttiere(&self) -> i32 {
        if self.nums { 44 } else { 0 }
    }

    fn zone_texte_x(&self) -> i32 {
        LISTE_L + MARGE + self.gouttiere()
    }

    fn lignes(&self) -> usize {
        ((self.f.toile.h - HAUT_TEXTE - 26) / LIGNE).max(1) as usize
    }

    fn colonnes(&self) -> usize {
        let avance = MONO13.glyphe('M').unwrap().avance;
        ((self.f.toile.w - self.zone_texte_x() - MARGE) * 64 / avance).max(1) as usize
    }

    fn suivre_curseur(&mut self) {
        let (ligne, colonne, _) = self.place();
        self.ligne_vue = self.ligne_vue.min(ligne).max((ligne + 1).saturating_sub(self.lignes()));
        if !self.wrap {
            self.colonne_vue = self.colonne_vue.min(colonne).max((colonne + 1).saturating_sub(self.colonnes()));
        } else {
            self.colonne_vue = 0;
        }
    }

    fn touche(&mut self, c: char) -> bool {
        let mut b = [0; 4];
        if self.recherche {
            match c {
                '\n' | '\u{1b}' => {
                    if c == '\n' {
                        self.chercher();
                    }
                    self.recherche = false;
                }
                '\x08' if self.motif_len > 0 => {
                    let m = core::str::from_utf8(&self.motif[..self.motif_len]).unwrap();
                    self.motif_len = m.char_indices().next_back().unwrap().0;
                }
                c if texte_saisi(c) && self.motif_len + c.len_utf8() <= 40 => {
                    let s = c.encode_utf8(&mut b);
                    self.motif[self.motif_len..self.motif_len + s.len()].copy_from_slice(s.as_bytes());
                    self.motif_len += s.len();
                }
                _ => return false,
            }
            return true;
        }
        if self.saisie_nom {
            match c {
                '\n' => self.ouvrir(),
                '\x08' if self.nom_selectionne => {
                    self.nom_len = 0;
                    self.nom_selectionne = false;
                }
                '\x08' if self.nom_len > 0 => {
                    let nom = core::str::from_utf8(&self.nom[..self.nom_len]).unwrap();
                    self.nom_len = nom.char_indices().next_back().unwrap().0;
                }
                c if texte_saisi(c) && !matches!(c, ' ' | '/') => {
                    let s = c.encode_utf8(&mut b);
                    let debut = if self.nom_selectionne { 0 } else { self.nom_len };
                    if debut + s.len() <= NOM_MAX {
                        self.nom[debut..debut + s.len()].copy_from_slice(s.as_bytes());
                        self.nom_len = debut + s.len();
                        self.nom_selectionne = false;
                    }
                }
                _ => return false,
            }
            return true;
        }
        match c {
            '\u{13}' => {
                self.enregistrer();
                return true;
            }
            '\u{06}' => {
                self.recherche = true;
                self.etat = "Recherche : saisissez le texte puis Entrée.";
                return true;
            }
            '\u{0E}' => {
                self.nouveau();
                return true;
            }
            '\u{1A}' => {
                self.defaire();
                return true;
            }
            '\u{19}' => {
                self.refaire();
                return true;
            }
            _ => {}
        }
        if self.ouvert_len == 0 {
            return false;
        }
        match c {
            '\u{E005}' | '\x08' if self.curseur > 0 => {
                let precedent = self.texte()[..self.curseur].char_indices().next_back().unwrap().0;
                if c == '\x08' {
                    self.memoriser();
                    self.donnees.copy_within(self.curseur..self.len, precedent);
                    self.len -= self.curseur - precedent;
                    self.modifie = true;
                    self.etat = "";
                }
                self.curseur = precedent;
            }
            '\u{E006}' if self.curseur < self.len => {
                self.curseur += self.texte()[self.curseur..].chars().next().unwrap().len_utf8();
            }
            '\u{E007}' => {
                let (_, _, debut) = self.place();
                self.curseur = debut;
            }
            '\u{E008}' => {
                let (_, _, debut) = self.place();
                let reste = &self.texte()[debut..];
                self.curseur = debut + reste.find('\n').unwrap_or(reste.len());
            }
            '\u{E001}' | '\u{E002}' | '\u{E003}' | '\u{E004}' => {
                let (ligne, colonne, _) = self.place();
                let cible = match c {
                    '\u{E001}' => ligne.saturating_sub(1),
                    '\u{E002}' => ligne + 1,
                    '\u{E003}' => ligne.saturating_sub(self.lignes()),
                    _ => ligne + self.lignes(),
                };
                let mut restant = self.texte();
                for _ in 0..cible {
                    let Some((_, suite)) = restant.split_once('\n') else { break };
                    restant = suite;
                }
                let l = restant.split('\n').next().unwrap();
                self.curseur = self.len - restant.len() + octet(l, colonne);
            }
            c if c == '\n' || c == '\t' || texte_saisi(c) => {
                let s = c.encode_utf8(&mut b);
                if self.len + s.len() > LIMITE {
                    self.etat = "Limite de 64 Kio atteinte.";
                    return true;
                }
                self.memoriser();
                self.donnees.copy_within(self.curseur..self.len, self.curseur + s.len());
                self.donnees[self.curseur..self.curseur + s.len()].copy_from_slice(s.as_bytes());
                self.curseur += s.len();
                self.len += s.len();
                self.modifie = true;
                self.etat = "";
            }
            _ => return false,
        }
        self.suivre_curseur();
        true
    }

    fn clic(&mut self, x: i32, y: i32) {
        let w = self.f.toile.w;
        if (8..36).contains(&y) {
            if x >= w - 100 {
                self.enregistrer();
            } else if x >= w - 168 {
                self.ouvrir();
            } else if x >= w - 248 {
                self.nouveau();
            } else if x >= w - 328 {
                self.supprimer();
            } else if x >= w - 400 {
                self.recherche = true;
            } else if x >= w - 468 {
                self.wrap = !self.wrap;
            } else if x < LISTE_L {
                self.saisie_nom = true;
                self.nom_selectionne = true;
            } else {
                self.saisie_nom = true;
                self.nom_selectionne = true;
            }
            return;
        }
        if x < LISTE_L && y >= HAUT_BARRE {
            let i = ((y - HAUT_BARRE - 8) / 22) as usize;
            let mut copie = [0u8; NOM_MAX];
            let mut cn = 0usize;
            if let Some(nom) = self.fichiers().nth(i) {
                cn = nom.len().min(NOM_MAX);
                copie[..cn].copy_from_slice(&nom.as_bytes()[..cn]);
            }
            if cn > 0 {
                if let Ok(s) = core::str::from_utf8(&copie[..cn]) {
                    let mut owned = [0u8; NOM_MAX];
                    owned[..cn].copy_from_slice(s.as_bytes());
                    if let Ok(s) = core::str::from_utf8(&owned[..cn]) {
                        self.charger_nom(s, self.confirmer);
                    }
                }
            }
            return;
        }
        if (HAUT_TEXTE..self.f.toile.h - 26).contains(&y) && self.ouvert_len > 0 {
            self.saisie_nom = false;
            let mut restant = self.texte();
            let cible = self.ligne_vue + ((y - HAUT_TEXTE) / LIGNE) as usize;
            for _ in 0..cible {
                let Some((_, suite)) = restant.split_once('\n') else { break };
                restant = suite;
            }
            let l = restant.split('\n').next().unwrap();
            let avance = MONO13.glyphe('M').unwrap().avance;
            let x = (x - self.zone_texte_x()).max(0);
            let colonne = ((x * 64 + avance / 2) / avance) as usize;
            self.curseur = self.len - restant.len() + octet(l, self.colonne_vue + colonne);
            self.suivre_curseur();
        }
    }

    fn dessiner(&mut self) {
        let (w, h) = (self.f.toile.w, self.f.toile.h);
        let (ligne, colonne, _) = self.place();
        let lignes = self.lignes();
        let colonnes = self.colonnes();
        let wrap = self.wrap;
        let gout = self.gouttiere();
        let zx = self.zone_texte_x();
        let nums = self.nums;
        let ouvert_len = self.ouvert_len;
        let saisie_nom = self.saisie_nom;
        let recherche = self.recherche;
        let wrap_on = self.wrap;
        let nom_sel = self.saisie_nom && self.nom_selectionne;
        let ligne_vue = self.ligne_vue;
        let colonne_vue = self.colonne_vue;
        let s_len = self.len;
        let curseur = self.curseur;
        let t = &mut self.f.toile;
        t.rect(0, 0, w, h, FOND);
        t.rect(0, 0, w, HAUT_BARRE, BARRE);
        t.rect(0, HAUT_BARRE, LISTE_L, h - HAUT_BARRE, 0x161618);
        for (x, l, titre) in [
            (w - 96, 88, "Enregistrer"),
            (w - 164, 60, "Ouvrir"),
            (w - 244, 72, "Nouveau"),
            (w - 324, 72, "Supprimer"),
            (w - 396, 64, "Chercher"),
            (w - 464, 60, if wrap_on { "Wrap" } else { "Brut" }),
        ] {
            t.rect_arrondi(x, 8, l, 28, 6, CHAMP, 255);
            t.ecrire(x + 6, 27, titre, TEXTE, &UI_GRAS, l - 12);
        }
        let nom = core::str::from_utf8(&self.nom[..self.nom_len]).unwrap();
        t.rect_arrondi(8, 8, LISTE_L - 16, 28, 6, if nom_sel { 0x28516A } else { CHAMP }, 255);
        t.ecrire(14, 27, if nom.is_empty() { "Nom du fichier" } else { nom }, TEXTE, &UI, LISTE_L - 28);
        if recherche {
            let m = core::str::from_utf8(&self.motif[..self.motif_len]).unwrap();
            t.rect_arrondi(LISTE_L + 8, 8, 180, 28, 6, 0x28516A, 255);
            t.ecrire(LISTE_L + 14, 27, if m.is_empty() { "Rechercher…" } else { m }, TEXTE, &UI, 168);
        }
        let liste = core::str::from_utf8(&self.liste[..self.liste_n]).unwrap_or("");
        let ouvert = core::str::from_utf8(&self.ouvert[..self.ouvert_len]).unwrap();
        for (i, f) in liste.lines().filter_map(Self::nom_liste).enumerate() {
            let y = HAUT_BARRE + 8 + i as i32 * 22;
            if y + 18 > h - 26 {
                break;
            }
            if f == ouvert {
                t.rect(4, y - 2, LISTE_L - 8, 20, SEL);
            }
            t.ecrire(10, y + 13, f, TEXTE, &PETIT, LISTE_L - 20);
        }
        let s = core::str::from_utf8(&self.donnees[..s_len]).unwrap();
        let t = &mut self.f.toile;
        if wrap {
            let mut y = HAUT_TEXTE;
            let mut nlig = 0usize;
            for (ni, l) in s.split('\n').enumerate() {
                if ni < ligne_vue {
                    continue;
                }
                if nlig >= lignes {
                    break;
                }
                if nums {
                    let mut nb = [0u8; 12];
                    let mut tb = Tampon::new(&mut nb);
                    let _ = write!(tb, "{}", ni + 1);
                    t.ecrire(LISTE_L + 4, y + 15, tb.texte(), DOUX, &PETIT, 38);
                }
                let mut reste = l;
                loop {
                    let vis = if reste.chars().count() > colonnes {
                        let cut = octet(reste, colonnes);
                        let shown = &reste[..cut];
                        reste = &reste[cut..];
                        shown
                    } else {
                        let shown = reste;
                        reste = "";
                        shown
                    };
                    t.ecrire(zx, y + 15, vis, TEXTE, &MONO13, w - zx - MARGE);
                    y += LIGNE;
                    nlig += 1;
                    if reste.is_empty() || nlig >= lignes {
                        break;
                    }
                }
            }
        } else {
            for (i, l) in s.split('\n').skip(ligne_vue).take(lignes).enumerate() {
                let debut = octet(l, colonne_vue);
                let visible = &l[debut..];
                let visible = &visible[..octet(visible, colonnes)];
                let mut buf = [0; 1024];
                let mut affiche = Tampon::new(&mut buf);
                for c in visible.chars() {
                    let _ = affiche.write_char(if matches!(c, '\t' | '\r') { ' ' } else { c });
                }
                let y = HAUT_TEXTE + i as i32 * LIGNE;
                if nums {
                    let mut nb = [0u8; 12];
                    let mut tb = Tampon::new(&mut nb);
                    let _ = write!(tb, "{}", ligne_vue + i + 1);
                    t.ecrire(LISTE_L + 4, y + 15, tb.texte(), DOUX, &PETIT, 38);
                }
                t.ecrire(zx, y + 15, affiche.texte(), TEXTE, &MONO13, w - zx - MARGE);
                let _ = gout;
            }
        }
        if !saisie_nom && !recherche && ouvert_len > 0 && ligne >= ligne_vue {
            let i = ligne - ligne_vue;
            if i < lignes {
                let y = HAUT_TEXTE + i as i32 * LIGNE;
                let col = if wrap { colonne } else { colonne.saturating_sub(colonne_vue) };
                if wrap || col < colonnes {
                    let ligne_txt = s.split('\n').nth(ligne).unwrap_or("");
                    let debut = if wrap { 0 } else { octet(ligne_txt, colonne_vue) };
                    let jusqua = octet(ligne_txt, colonne.min(ligne_txt.chars().count()));
                    let dx = if jusqua >= debut { MONO13.largeur(&ligne_txt[debut..jusqua]) } else { 0 };
                    t.rect(zx + dx, y + 2, 2, 16, ACCENT);
                }
            }
        }
        let _ = curseur;
        let mut info = [0; 240];
        let mut info = Tampon::new(&mut info);
        let mots = s.split_whitespace().count();
        let _ = write!(
            info,
            "{}{}   {} car.  {} mots   {}",
            ouvert,
            if self.modifie { " • modifié" } else { "" },
            s.chars().count(),
            mots,
            self.etat
        );
        t.rect(0, h - 26, w, 26, BARRE);
        t.ecrire(MARGE, h - 8, info.texte(), DOUX, &PETIT, w - MARGE * 2);
        self.f.presenter();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let Some(f) = Fenetre::ouvrir(0, "Notes", 820, 520) else { sys::exit(1) };
    let Some(buf) = sys::mem_alloc(4 * LIMITE + 1) else { sys::exit(2) };
    let tout = unsafe { core::slice::from_raw_parts_mut(buf, 4 * LIMITE + 1) };
    let (donnees, reste) = tout.split_at_mut(LIMITE);
    let (lecture, reste) = reste.split_at_mut(LIMITE + 1);
    let (annuler, retablir) = reste.split_at_mut(LIMITE);
    let mut notes = Notes {
        f,
        donnees,
        lecture,
        liste: [0; 3000],
        liste_n: 0,
        len: 0,
        curseur: 0,
        ligne_vue: 0,
        colonne_vue: 0,
        nom: [0; NOM_MAX],
        nom_len: 9,
        ouvert: [0; NOM_MAX],
        ouvert_len: 0,
        saisie_nom: true,
        nom_selectionne: true,
        recherche: false,
        motif: [0; 40],
        motif_len: 0,
        wrap: true,
        nums: true,
        modifie: false,
        confirmer: false,
        etat: "",
        annuler,
        annuler_len: 0,
        annuler_curseur: 0,
        peut_annuler: false,
        retablir,
        retablir_len: 0,
        retablir_curseur: 0,
        peut_retablir: false,
    };
    notes.nom[..9].copy_from_slice(b"notes.txt");
    notes.rafraichir_liste();
    notes.ouvrir();
    notes.dessiner();
    loop {
        let mut change = false;
        while let Some(e) = notes.f.evenement() {
            match e.kind {
                EV_KEY => change |= char::from_u32(e.a).is_some_and(|c| notes.touche(c)),
                EV_CLIC => {
                    notes.clic(e.dx, e.dy);
                    change = true;
                }
                EV_TAILLE => {
                    if notes.f.redimensionner(e.dx, e.dy) {
                        notes.suivre_curseur();
                        change = true;
                    }
                }
                EV_MOLETTE => {
                    let total = notes.texte().bytes().filter(|&c| c == b'\n').count() + 1;
                    let max = total.saturating_sub(notes.lignes());
                    notes.ligne_vue = notes.ligne_vue.saturating_add_signed(e.dy.clamp(-3, 3) as isize * 3).min(max);
                    change = true;
                }
                _ => {}
            }
        }
        if change {
            notes.dessiner();
        }
        sys::sleep_ms(20);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    sys::exit(101)
}
