//! banc <url|fichier> <sortie.ppm> [largeur] [hauteur max]
extern crate alloc;

#[path = "../../../navigateur/src/css.rs"]
mod css;
#[path = "../../../navigateur/src/dom.rs"]
mod dom;
#[path = "../../../navigateur/src/images.rs"]
mod images;
#[allow(dead_code)]
#[path = "../../../navigateur/src/maths.rs"]
mod maths;
#[path = "../../../navigateur/src/mise_en_page.rs"]
mod mise_en_page;
#[path = "../../../navigateur/src/style.rs"]
mod style;

use images::{decoder, url_image, Catalogue, MAX_IMAGES};
use mise_en_page::{mettre_en_page_images, Cmd, Rendu, Visuels, POLICES};
use std::process::Command;

const UA: &str = include_str!("../../../navigateur/src/ua.css");

fn recuperer(u: &str) -> Vec<u8> {
    if !u.contains("://") {
        return std::fs::read(u).unwrap_or_default();
    }
    Command::new("curl").args(["-sL", "--max-time", "20", "-A", "Mozilla/5.0 (R OS) Navigateur/0.1", u]).output().map(|o| o.stdout).unwrap_or_default()
}

fn resoudre(base: &str, c: &str) -> Option<String> {
    let c = c.trim();
    if !base.contains("://") {
        if c.starts_with('/') {
            return Some(c.to_string());
        }
        let dossier = base.rsplit_once('/').map(|(d, _)| d).unwrap_or(".");
        return Some(format!("{dossier}/{c}"));
    }
    let (schema, reste) = base.split_once("://").unwrap_or(("http", base));
    let hote = reste.split('/').next().unwrap_or("");
    if c.starts_with("http://") || c.starts_with("https://") {
        return Some(c.to_string());
    }
    if let Some(r) = c.strip_prefix("//") {
        return Some(format!("{}://{}", schema, r));
    }
    if c.starts_with('/') {
        return Some(format!("{}://{}{}", schema, hote, c));
    }
    let chemin = reste.split(['?', '#']).next().unwrap_or(reste);
    let dossier = match chemin.rfind('/') {
        Some(p) if p >= hote.len() => &chemin[..p + 1],
        _ => "",
    };
    Some(if dossier.is_empty() { format!("{}://{}/{}", schema, hote, c) } else { format!("{}://{}{}", schema, dossier, c) })
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let url = &a[1];
    let sortie = &a[2];
    let lw: i32 = a.get(3).and_then(|x| x.parse().ok()).unwrap_or(982);
    let hmax: i32 = a.get(4).and_then(|x| x.parse().ok()).unwrap_or(3000);
    let t0 = std::time::Instant::now();
    let html = recuperer(url);
    let d0 = dom::analyser(&html);
    let mut css_txt = Vec::new();
    for s in &d0.feuilles {
        match s {
            dom::Source::Interne(t) => css_txt.push(t.clone()),
            dom::Source::Lien(h) => {
                let base = std::env::var("BASE").unwrap_or(url.clone());
                if let Some(u) = resoudre(&base, h) {
                    let b = recuperer(&u);
                    let mut t = String::new();
                    dom::decoder(&b, &mut t, false);
                    eprintln!("feuille {} ({} o)", u, t.len());
                    css_txt.push(t);
                }
            }
        }
    }
    let t1 = std::time::Instant::now();
    let w = lw as f32;
    let vh = 600.0;
    let m = css::Media { largeur: w, hauteur: vh };
    let mut regles = Vec::new();
    css::analyser(UA, &m, &mut regles);
    let nb_ua = regles.len();
    for c in &css_txt {
        css::analyser(c, &m, &mut regles);
    }
    let idx = css::Index::construire(&regles);
    let mut ctx = style::Ctx { vw: w, vh, rem: 16.0 };
    let st = style::cascade(&d0, &regles, nb_ua, &idx, &mut ctx);
    if std::env::var("DIAG").is_ok() { diag(&d0, &st); }
    let base = std::env::var("BASE").unwrap_or(url.clone());
    let mut cat = Catalogue::vide();
    let mut urls = Vec::new();
    for n in &d0.n {
        if n.balise == "img" {
            if let Some(u) = url_image(n.attr("src"), n.attr("srcset")) {
                if let Some(r) = resoudre(&base, &u) {
                    if urls.len() < MAX_IMAGES && !urls.iter().any(|x| x == &r) {
                        urls.push(r);
                    }
                }
            }
        }
    }
    for s in &st {
        if let Some(u) = s.fond_img.as_deref() {
            if let Some(r) = resoudre(&base, u) {
                if urls.len() < MAX_IMAGES && !urls.iter().any(|x| x == &r) {
                    urls.push(r);
                }
            }
        }
    }
    for u in urls {
        let b = recuperer(&u);
        let img = decoder(&b);
        eprintln!("image {} ({} o) → {}", u, b.len(), if img.is_some() { "ok" } else { "échec" });
        cat.par_url.push((u, img.map(std::sync::Arc::new)));
    }
    let mut img_noeud = vec![None; d0.n.len()];
    let mut fond_noeud = vec![None; d0.n.len()];
    for i in 0..d0.n.len() {
        if d0.n[i].balise == "img" {
            if let Some(u) = url_image(d0.n[i].attr("src"), d0.n[i].attr("srcset")) {
                if let Some(r) = resoudre(&base, &u) {
                    img_noeud[i] = cat.par_url.iter().position(|(x, im)| x == &r && im.is_some()).map(|k| k as u16);
                }
            }
        }
        if let Some(u) = st[i].fond_img.as_deref() {
            if let Some(r) = resoudre(&base, u) {
                fond_noeud[i] = cat.par_url.iter().position(|(x, im)| x == &r && im.is_some()).map(|k| k as u16);
            }
        }
    }
    let vis = Visuels { cat: &cat, img: &img_noeud, fond: &fond_noeud };
    let r: Rendu = mettre_en_page_images(&d0, &st, &ctx, w, vis);
    let t2 = std::time::Instant::now();
    eprintln!(
        "{} nœuds, {} règles, {} ordres, hauteur {} — réseau {:?}, moteur {:?}",
        d0.n.len(),
        regles.len(),
        r.cmds.len(),
        r.hauteur,
        t1 - t0,
        t2 - t1
    );
    let h = r.hauteur.clamp(100, hmax);
    let mut px = vec![r.fond & 0xFFFFFF; (lw * h) as usize];
    let mut t = ros_user::dessin::Toile { px: px.as_mut_ptr(), w: lw, h };
    for c in &r.cmds {
        match *c {
            Cmd::Rect { x, y, w, h: hh, c, r: ra } => {
                let al = c >> 24;
                if al == 0 || w <= 0 || hh <= 0 {
                    continue;
                }
                if ra > 0 {
                    t.rect_arrondi(x, y, w, hh, ra as i32, c & 0xFFFFFF, al);
                } else if al >= 255 {
                    t.rect(x, y, w, hh, c & 0xFFFFFF);
                } else {
                    t.rect_alpha(x, y, w, hh, c & 0xFFFFFF, al);
                }
            }
            Cmd::Texte { x, y, deb, fin, c, p } => {
                if y > h + 60 {
                    continue;
                }
                let s = r.texte.get(deb as usize..fin as usize).unwrap_or("");
                t.ecrire(x, y, s, c & 0xFFFFFF, POLICES[p as usize], 100_000);
            }
            Cmd::Image { x, y, w, h: hh, id, cx, cy, cw, ch } => {
                if let Some(im) = r.images.get(id as usize) {
                    t.image(x, y, w, hh, &im.px, im.w as i32, im.h as i32, (cx, cy, cx + cw, cy + ch));
                }
            }
            _ => {}
        }
    }
    let mut out = format!("P6 {} {} 255\n", lw, h).into_bytes();
    for p in &px {
        out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
    }
    std::fs::write(sortie, out).unwrap();
}

#[allow(dead_code)]
pub fn diag(d: &dom::Dom, st: &[style::Style]) {
    for (i, n) in d.n.iter().enumerate().take(40) {
        eprintln!("{} {:?} parent={} aff={:?} taille={} fond={:x} coul={:x}", i, if n.balise.is_empty() { &n.texte[..n.texte.len().min(20)] } else { &n.balise }, n.parent, st[i].aff, st[i].taille, st[i].fond, st[i].couleur);
    }
}
