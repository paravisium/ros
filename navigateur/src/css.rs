//! Feuilles de style : analyse (règles, @media, déclarations), sélecteurs
//! (balise, .classe, #id, [attr], :not/:is/:where, :first-child, nth-child,
//! combinateurs « », >, +, ~) et spécificité.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::dom::Dom;

#[derive(Clone)]
pub enum Simple {
    Tag(String),
    Id(String),
    Classe(String),
    /// nom, opérateur (0 présent, 1 =, 2 ~=, 3 |=, 4 ^=, 5 $=, 6 *=), valeur, insensible à la casse
    Attr(String, u8, String, bool),
    Pseudo(Pseudo),
}

#[derive(Clone)]
pub enum Pseudo {
    Jamais,
    Premier,
    Dernier,
    Seul,
    /// a, b, depuis la fin, du même type
    Nieme(i32, i32, bool, bool),
    Racine,
    Lien,
    Vide,
    Non(Vec<Sel>),
    Est(Vec<Sel>),
}

#[derive(Clone)]
pub struct Sel {
    /// Composés de gauche à droite ; combinateur qui précède (0 descendant, 1 >, 2 +, 3 ~).
    pub parts: Vec<(Vec<Simple>, u8)>,
    pub spec: u32,
}

pub struct Decl {
    pub prop: String,
    pub val: String,
    pub imp: bool,
}

pub struct Regle {
    pub sels: Vec<Sel>,
    pub decls: Vec<Decl>,
}

pub struct Media {
    pub largeur: f32,
    pub hauteur: f32,
}

// ---------------------------------------------------------------------------
// Analyse
// ---------------------------------------------------------------------------

fn sans_commentaires(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut reste = s;
    while let Some(p) = reste.find("/*") {
        o.push_str(&reste[..p]);
        match reste[p + 2..].find("*/") {
            Some(f) => reste = &reste[p + 2 + f + 2..],
            None => {
                reste = "";
                break;
            }
        }
    }
    o.push_str(reste);
    o
}

/// Premier indice où `arret` est vrai, hors chaînes, parenthèses et crochets.
fn chercher_hors(s: &[u8], mut i: usize, arret: impl Fn(u8) -> bool) -> usize {
    let mut prof = 0i32;
    while i < s.len() {
        let c = s[i];
        if c == b'"' || c == b'\'' {
            i += 1;
            while i < s.len() && s[i] != c {
                if s[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
        } else if prof <= 0 && arret(c) {
            return i;
        } else if c == b'(' || c == b'[' {
            prof += 1;
        } else if c == b')' || c == b']' {
            prof -= 1;
        }
        i += 1;
    }
    s.len()
}

/// Accolade fermante correspondant à celle en `k`.
fn fermante(s: &[u8], k: usize) -> usize {
    let mut prof = 0;
    let mut i = k;
    while i < s.len() {
        let c = s[i];
        if c == b'"' || c == b'\'' {
            i += 1;
            while i < s.len() && s[i] != c {
                if s[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
        } else if c == b'{' {
            prof += 1;
        } else if c == b'}' {
            prof -= 1;
            if prof == 0 {
                return i;
            }
        }
        i += 1;
    }
    s.len()
}

fn texte(s: &[u8]) -> &str {
    core::str::from_utf8(s).unwrap_or("").trim()
}

/// Ajoute les règles de `src` (les @media sont évalués avec `m`). Renvoie les @import.
pub fn analyser(src: &str, m: &Media, regles: &mut Vec<Regle>) -> Vec<String> {
    let s = sans_commentaires(src);
    let mut imports = Vec::new();
    bloc(s.as_bytes(), m, regles, &mut imports);
    imports
}

fn bloc(s: &[u8], m: &Media, regles: &mut Vec<Regle>, imports: &mut Vec<String>) {
    let mut i = 0;
    while i < s.len() {
        while i < s.len() && (s[i].is_ascii_whitespace() || s[i] == b';' || s[i] == b'}') {
            i += 1;
        }
        if i >= s.len() {
            break;
        }
        if s[i] == b'@' {
            let mut j = i + 1;
            while j < s.len() && (s[j].is_ascii_alphanumeric() || s[j] == b'-') {
                j += 1;
            }
            let nom = texte(&s[i + 1..j]).to_ascii_lowercase();
            let k = chercher_hors(s, j, |c| c == b'{' || c == b';');
            if k >= s.len() {
                break;
            }
            let prelude = texte(&s[j..k]);
            if s[k] == b';' {
                if nom == "import" {
                    if let Some(u) = url_import(prelude, m) {
                        imports.push(u);
                    }
                }
                i = k + 1;
                continue;
            }
            let fin = fermante(s, k);
            let dedans = &s[k + 1..fin.min(s.len())];
            let ok = match nom.as_str() {
                "media" => media_ok(prelude, m),
                "supports" => !prelude.trim_start().to_ascii_lowercase().starts_with("not"),
                "layer" | "document" | "-moz-document" | "scope" => true,
                _ => false,
            };
            if ok {
                bloc(dedans, m, regles, imports);
            }
            i = fin + 1;
            continue;
        }
        let k = chercher_hors(s, i, |c| c == b'{');
        if k >= s.len() {
            break;
        }
        let fin = fermante(s, k);
        let sels = selecteurs(texte(&s[i..k]));
        if !sels.is_empty() {
            let decls = declarations(&s[k + 1..fin.min(s.len())]);
            if !decls.is_empty() {
                regles.push(Regle { sels, decls });
            }
        }
        i = fin + 1;
    }
}

fn url_import(p: &str, m: &Media) -> Option<String> {
    let p = p.trim();
    let (u, reste) = if let Some(r) = p.strip_prefix("url(") {
        let f = r.find(')')?;
        (r[..f].trim().trim_matches(|c| c == '"' || c == '\''), &r[f + 1..])
    } else {
        let q = p.chars().next()?;
        if q != '"' && q != '\'' {
            return None;
        }
        let f = p[1..].find(q)?;
        (&p[1..1 + f], &p[2 + f..])
    };
    let reste = reste.trim();
    if !reste.is_empty() && !media_ok(reste, m) {
        return None;
    }
    Some(String::from(u))
}

/// Déclarations « prop: valeur [!important] ; … » (règles imbriquées ignorées).
pub fn declarations(s: &[u8]) -> Vec<Decl> {
    let mut v = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let f = chercher_hors(s, i, |c| c == b';' || c == b'{');
        if f < s.len() && s[f] == b'{' {
            // règle imbriquée (CSS nesting) : ignorée
            let fin = fermante(s, f);
            i = fin + 1;
            continue;
        }
        let d = texte(&s[i..f]);
        i = f + 1;
        let Some(p) = d.find(':') else { continue };
        let prop = d[..p].trim().to_ascii_lowercase();
        let mut val = d[p + 1..].trim();
        let mut imp = false;
        if let Some(x) = val.rfind('!') {
            if val[x + 1..].trim().eq_ignore_ascii_case("important") {
                imp = true;
                val = val[..x].trim();
            }
        }
        if prop.is_empty() || val.is_empty() {
            continue;
        }
        v.push(Decl { prop, val: String::from(val), imp });
    }
    v
}

// ---------------------------------------------------------------------------
// @media
// ---------------------------------------------------------------------------

fn longueur_media(v: &str) -> Option<f32> {
    let v = v.trim();
    let (n, u) = v.split_at(v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len()));
    let n: f32 = n.trim().parse().ok()?;
    Some(match u {
        "em" | "rem" => n * 16.0,
        "" | "px" => n,
        _ => return None,
    })
}

pub fn media_ok(p: &str, m: &Media) -> bool {
    let p = p.to_ascii_lowercase();
    p.split(',').any(|q| requete(q.trim(), m))
}

fn requete(q: &str, m: &Media) -> bool {
    let mut q = q;
    let mut non = false;
    if let Some(r) = q.strip_prefix("not ") {
        non = true;
        q = r;
    }
    let q = q.strip_prefix("only ").unwrap_or(q);
    let mut ok = true;
    for partie in q.split(" and ") {
        let t = partie.trim();
        if t.is_empty() {
            continue;
        }
        let r = if let Some(c) = t.strip_prefix('(') {
            condition(c.trim_end_matches(')'), m)
        } else {
            matches!(t, "all" | "screen")
        };
        ok &= r;
    }
    ok != non
}

fn condition(c: &str, m: &Media) -> bool {
    let c = c.trim();
    if let Some(r) = c.strip_prefix("not ") {
        return !condition(r.trim().trim_start_matches('(').trim_end_matches(')'), m);
    }
    if let Some((k, v)) = c.split_once(':') {
        let (k, v) = (k.trim(), v.trim());
        return match k {
            "min-width" => longueur_media(v).is_some_and(|x| m.largeur >= x),
            "max-width" => longueur_media(v).is_some_and(|x| m.largeur <= x),
            "min-height" => longueur_media(v).is_some_and(|x| m.hauteur >= x),
            "max-height" => longueur_media(v).is_some_and(|x| m.hauteur <= x),
            "orientation" => (v == "landscape") == (m.largeur >= m.hauteur),
            "prefers-color-scheme" => v == "light",
            "prefers-reduced-motion" => v == "reduce",
            "hover" | "any-hover" => v == "hover",
            "pointer" | "any-pointer" => v == "fine",
            "prefers-contrast" => v == "no-preference",
            _ => false,
        };
    }
    // syntaxe d'intervalle : (width >= 600px), (400px <= width <= 800px)
    let jetons: Vec<&str> = c.split_ascii_whitespace().collect();
    if jetons.len() >= 3 {
        let mut ok = true;
        let mut k = 0;
        while k + 2 < jetons.len() {
            let (a, op, b) = (jetons[k], jetons[k + 1], jetons[k + 2]);
            let val = |s: &str| -> Option<f32> {
                match s {
                    "width" => Some(m.largeur),
                    "height" => Some(m.hauteur),
                    _ => longueur_media(s),
                }
            };
            let (Some(x), Some(y)) = (val(a), val(b)) else { return false };
            ok &= match op {
                ">=" => x >= y,
                "<=" => x <= y,
                ">" => x > y,
                "<" => x < y,
                "=" => x == y,
                _ => false,
            };
            k += 2;
        }
        return ok;
    }
    matches!(c, "color" | "hover" | "pointer")
}

// ---------------------------------------------------------------------------
// Sélecteurs
// ---------------------------------------------------------------------------

/// Liste « a, b, c » (les sélecteurs invalides sont écartés).
pub fn selecteurs(s: &str) -> Vec<Sel> {
    let b = s.as_bytes();
    let mut v = Vec::new();
    let mut i = 0;
    while i <= b.len() {
        let f = chercher_hors(b, i, |c| c == b',');
        if let Some(x) = selecteur(texte(&b[i..f.min(b.len())])) {
            v.push(x);
        }
        i = f + 1;
    }
    v
}

fn ident_debut(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'-' || c == b'_' || c >= 0x80
}

fn ident(b: &[u8], mut i: usize) -> (String, usize) {
    let mut s = String::new();
    while i < b.len() {
        let c = b[i];
        if c == b'\\' && i + 1 < b.len() {
            s.push(b[i + 1] as char);
            i += 2;
            continue;
        }
        if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c >= 0x80 {
            // octets UTF-8 recopiés tels quels
            let l = match c {
                0xC0..=0xDF => 2,
                0xE0..=0xEF => 3,
                0xF0..=0xF7 => 4,
                _ => 1,
            };
            if let Ok(x) = core::str::from_utf8(&b[i..(i + l).min(b.len())]) {
                s.push_str(x);
            }
            i += l;
        } else {
            break;
        }
    }
    (s, i)
}

/// Fin de la parenthèse ouverte en `i - 1`.
fn fin_parenthese(b: &[u8], mut i: usize) -> usize {
    let mut prof = 1;
    while i < b.len() {
        match b[i] {
            b'(' => prof += 1,
            b')' => {
                prof -= 1;
                if prof == 0 {
                    return i;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

fn anb(s: &str) -> Option<(i32, i32)> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    let s = s.split("of").next().unwrap_or("");
    Some(match s {
        "odd" => (2, 1),
        "even" => (2, 0),
        _ => {
            if let Some(p) = s.find('n') {
                let a = match &s[..p] {
                    "" | "+" => 1,
                    "-" => -1,
                    x => x.parse().ok()?,
                };
                let r = &s[p + 1..];
                let b = if r.is_empty() { 0 } else { r.trim_start_matches('+').parse().ok()? };
                (a, b)
            } else {
                (0, s.trim_start_matches('+').parse().ok()?)
            }
        }
    })
}

fn selecteur(s: &str) -> Option<Sel> {
    let b = s.as_bytes();
    if b.is_empty() {
        return None;
    }
    let mut i = 0;
    let mut parts = Vec::new();
    let mut spec = 0u32;
    let mut comb = 0u8;
    loop {
        let mut comp = Vec::new();
        let mut vu = false;
        while i < b.len() {
            let c = b[i];
            match c {
                b'*' => {
                    vu = true;
                    i += 1;
                }
                b'#' => {
                    let (x, j) = ident(b, i + 1);
                    if x.is_empty() {
                        return None;
                    }
                    comp.push(Simple::Id(x));
                    spec += 1 << 20;
                    vu = true;
                    i = j;
                }
                b'.' => {
                    let (x, j) = ident(b, i + 1);
                    if x.is_empty() {
                        return None;
                    }
                    comp.push(Simple::Classe(x));
                    spec += 1 << 10;
                    vu = true;
                    i = j;
                }
                b'[' => {
                    let f = chercher_hors(b, i + 1, |c| c == b']');
                    let dedans = texte(&b[i + 1..f.min(b.len())]);
                    comp.push(attribut(dedans)?);
                    spec += 1 << 10;
                    vu = true;
                    i = f + 1;
                }
                b':' => {
                    let elem = i + 1 < b.len() && b[i + 1] == b':';
                    let (nom, mut j) = ident(b, i + if elem { 2 } else { 1 });
                    let nom = nom.to_ascii_lowercase();
                    let mut args = "";
                    if j < b.len() && b[j] == b'(' {
                        let f = fin_parenthese(b, j + 1);
                        args = texte(&b[j + 1..f.min(b.len())]);
                        j = f + 1;
                    }
                    i = j;
                    vu = true;
                    if elem {
                        comp.push(Simple::Pseudo(Pseudo::Jamais));
                        spec += 1;
                        continue;
                    }
                    let p = match nom.as_str() {
                        "first-child" => Pseudo::Premier,
                        "last-child" => Pseudo::Dernier,
                        "only-child" => Pseudo::Seul,
                        "first-of-type" => Pseudo::Nieme(0, 1, false, true),
                        "last-of-type" => Pseudo::Nieme(0, 1, true, true),
                        "nth-child" => anb(args).map(|(a, b)| Pseudo::Nieme(a, b, false, false))?,
                        "nth-last-child" => anb(args).map(|(a, b)| Pseudo::Nieme(a, b, true, false))?,
                        "nth-of-type" => anb(args).map(|(a, b)| Pseudo::Nieme(a, b, false, true))?,
                        "nth-last-of-type" => anb(args).map(|(a, b)| Pseudo::Nieme(a, b, true, true))?,
                        "root" => Pseudo::Racine,
                        "link" | "any-link" => Pseudo::Lien,
                        "empty" => Pseudo::Vide,
                        "not" => {
                            let l = selecteurs(args);
                            if l.is_empty() {
                                return None;
                            }
                            spec += l.iter().map(|x| x.spec).max().unwrap_or(0);
                            Pseudo::Non(l)
                        }
                        "is" | "matches" | "-webkit-any" | "-moz-any" => {
                            let l = selecteurs(args);
                            spec += l.iter().map(|x| x.spec).max().unwrap_or(0);
                            if l.is_empty() { Pseudo::Jamais } else { Pseudo::Est(l) }
                        }
                        "where" => {
                            let l = selecteurs(args);
                            if l.is_empty() { Pseudo::Jamais } else { Pseudo::Est(l) }
                        }
                        // pseudo-éléments à l'ancienne (:before) et états d'interaction
                        _ => Pseudo::Jamais,
                    };
                    if !matches!(nom.as_str(), "is" | "matches" | "where" | "not" | "-webkit-any" | "-moz-any") {
                        spec += 1 << 10;
                    }
                    comp.push(Simple::Pseudo(p));
                }
                b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'+' | b'~' => break,
                _ if ident_debut(c) => {
                    let (x, j) = ident(b, i);
                    comp.push(Simple::Tag(x.to_ascii_lowercase()));
                    spec += 1;
                    vu = true;
                    i = j;
                }
                _ => return None,
            }
        }
        if !vu {
            return None;
        }
        parts.push((comp, comb));
        let mut blanc = false;
        while i < b.len() && b[i].is_ascii_whitespace() {
            blanc = true;
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        comb = match b[i] {
            b'>' => {
                i += 1;
                1
            }
            b'+' => {
                i += 1;
                2
            }
            b'~' => {
                i += 1;
                3
            }
            _ if blanc => 0,
            _ => return None,
        };
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            return None;
        }
    }
    Some(Sel { parts, spec })
}

fn attribut(s: &str) -> Option<Simple> {
    let ops = ["~=", "|=", "^=", "$=", "*=", "="];
    for (k, op) in ops.iter().enumerate() {
        if let Some(p) = s.find(op) {
            let nom = s[..p].trim().to_ascii_lowercase();
            let mut v = s[p + op.len()..].trim();
            let mut ci = false;
            if v.ends_with(" i") || v.ends_with(" I") {
                ci = true;
                v = v[..v.len() - 2].trim();
            }
            let v = v.trim_matches(|c| c == '"' || c == '\'');
            let code = match k {
                0 => 2,
                1 => 3,
                2 => 4,
                3 => 5,
                4 => 6,
                _ => 1,
            };
            return Some(Simple::Attr(nom, code, String::from(v), ci));
        }
    }
    let nom = s.trim().to_ascii_lowercase();
    if nom.is_empty() {
        return None;
    }
    Some(Simple::Attr(nom, 0, String::new(), false))
}

// ---------------------------------------------------------------------------
// Correspondance
// ---------------------------------------------------------------------------

fn est_element(d: &Dom, n: usize) -> bool {
    n != 0 && !d.n[n].est_texte()
}

fn frere_prec(d: &Dom, n: usize) -> Option<usize> {
    let p = d.n[n].parent;
    let e = &d.n[p].enfants;
    let k = e.iter().position(|&x| x == n)?;
    e[..k].iter().rev().copied().find(|&x| est_element(d, x))
}

/// Position (1…) parmi les éléments frères, éventuellement du même type, depuis la fin.
fn position(d: &Dom, n: usize, fin: bool, type_: bool) -> i32 {
    let p = d.n[n].parent;
    let mut k = 0;
    let freres = &d.n[p].enfants;
    let it: &mut dyn Iterator<Item = &usize> = if fin { &mut freres.iter().rev() } else { &mut freres.iter() };
    for &x in it {
        if !est_element(d, x) || (type_ && d.n[x].balise != d.n[n].balise) {
            continue;
        }
        k += 1;
        if x == n {
            break;
        }
    }
    k
}

fn simple_ok(d: &Dom, s: &Simple, n: usize) -> bool {
    let nd = &d.n[n];
    match s {
        Simple::Tag(t) => nd.balise == *t,
        Simple::Id(x) => nd.id == *x,
        Simple::Classe(c) => nd.classes.iter().any(|k| k == c),
        Simple::Attr(nom, op, v, ci) => {
            let Some(a) = nd.attr(nom) else { return false };
            let eq = |x: &str, y: &str| if *ci { x.eq_ignore_ascii_case(y) } else { x == y };
            match op {
                0 => true,
                1 => eq(a, v),
                2 => a.split_ascii_whitespace().any(|w| eq(w, v)),
                3 => eq(a, v) || (a.len() > v.len() && eq(&a[..v.len()], v) && a.as_bytes()[v.len()] == b'-'),
                4 => !v.is_empty() && a.len() >= v.len() && a.is_char_boundary(v.len()) && eq(&a[..v.len()], v),
                5 => !v.is_empty() && a.len() >= v.len() && a.is_char_boundary(a.len() - v.len()) && eq(&a[a.len() - v.len()..], v),
                _ => !v.is_empty() && if *ci { a.to_ascii_lowercase().contains(&v.to_ascii_lowercase()) } else { a.contains(v.as_str()) },
            }
        }
        Simple::Pseudo(p) => match p {
            Pseudo::Jamais => false,
            Pseudo::Premier => position(d, n, false, false) == 1,
            Pseudo::Dernier => position(d, n, true, false) == 1,
            Pseudo::Seul => position(d, n, false, false) == 1 && position(d, n, true, false) == 1,
            Pseudo::Nieme(a, b, fin, ty) => {
                let k = position(d, n, *fin, *ty);
                if *a == 0 { k == *b } else { (k - b) % a == 0 && (k - b) / a >= 0 }
            }
            Pseudo::Racine => nd.balise == "html",
            Pseudo::Lien => (nd.balise == "a" || nd.balise == "area") && nd.attr("href").is_some(),
            Pseudo::Vide => nd.enfants.is_empty(),
            Pseudo::Non(l) => !l.iter().any(|x| correspond(d, x, n)),
            Pseudo::Est(l) => l.iter().any(|x| correspond(d, x, n)),
        },
    }
}

fn compose_ok(d: &Dom, c: &[Simple], n: usize) -> bool {
    c.iter().all(|s| simple_ok(d, s, n))
}

fn corr(d: &Dom, parts: &[(Vec<Simple>, u8)], k: usize, n: usize) -> bool {
    if !compose_ok(d, &parts[k].0, n) {
        return false;
    }
    if k == 0 {
        return true;
    }
    match parts[k].1 {
        0 => {
            let mut p = d.n[n].parent;
            while p != 0 {
                if corr(d, parts, k - 1, p) {
                    return true;
                }
                p = d.n[p].parent;
            }
            false
        }
        1 => {
            let p = d.n[n].parent;
            p != 0 && corr(d, parts, k - 1, p)
        }
        2 => frere_prec(d, n).is_some_and(|f| corr(d, parts, k - 1, f)),
        _ => {
            let mut f = frere_prec(d, n);
            while let Some(x) = f {
                if corr(d, parts, k - 1, x) {
                    return true;
                }
                f = frere_prec(d, x);
            }
            false
        }
    }
}

pub fn correspond(d: &Dom, s: &Sel, n: usize) -> bool {
    !s.parts.is_empty() && corr(d, &s.parts, s.parts.len() - 1, n)
}

// ---------------------------------------------------------------------------
// Index des règles par clé du composé le plus à droite
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct Index {
    ids: BTreeMap<String, Vec<(u32, u32)>>,
    classes: BTreeMap<String, Vec<(u32, u32)>>,
    tags: BTreeMap<String, Vec<(u32, u32)>>,
    autres: Vec<(u32, u32)>,
}

impl Index {
    pub fn construire(regles: &[Regle]) -> Self {
        let mut x = Index::default();
        for (ri, r) in regles.iter().enumerate() {
            for (si, s) in r.sels.iter().enumerate() {
                let e = (ri as u32, si as u32);
                let dernier = &s.parts[s.parts.len() - 1].0;
                let mut place = false;
                for simple in dernier {
                    if let Simple::Id(i) = simple {
                        x.ids.entry(i.clone()).or_default().push(e);
                        place = true;
                        break;
                    }
                }
                if !place {
                    for simple in dernier {
                        if let Simple::Classe(c) = simple {
                            x.classes.entry(c.clone()).or_default().push(e);
                            place = true;
                            break;
                        }
                    }
                }
                if !place {
                    for simple in dernier {
                        if let Simple::Tag(t) = simple {
                            x.tags.entry(t.clone()).or_default().push(e);
                            place = true;
                            break;
                        }
                    }
                }
                if !place {
                    x.autres.push(e);
                }
            }
        }
        x
    }

    /// Couples (règle, sélecteur) candidats pour l'élément `n`.
    pub fn candidats(&self, d: &Dom, n: usize, out: &mut Vec<(u32, u32)>) {
        out.clear();
        let nd = &d.n[n];
        out.extend_from_slice(&self.autres);
        if !nd.id.is_empty() {
            if let Some(v) = self.ids.get(&nd.id) {
                out.extend_from_slice(v);
            }
        }
        for c in &nd.classes {
            if let Some(v) = self.classes.get(c) {
                out.extend_from_slice(v);
            }
        }
        if let Some(v) = self.tags.get(&nd.balise) {
            out.extend_from_slice(v);
        }
        out.sort_unstable();
        out.dedup();
    }
}
