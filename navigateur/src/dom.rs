//! Arbre HTML : analyse tolérante d'une page en éléments et en textes.
//!
//! Pas de JavaScript : les <script> sont ignorés, les <noscript> affichés.
//! Fermetures implicites usuelles (p, li, dt/dd, tr, td/th, option…).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

pub struct Noeud {
    pub balise: String, // vide pour un texte
    pub texte: String,
    pub id: String,
    pub classes: Vec<String>,
    pub attrs: Vec<(String, String)>,
    pub parent: usize,
    pub enfants: Vec<usize>,
}

impl Noeud {
    pub fn nouveau(balise: &str, parent: usize) -> Self {
        Self {
            balise: String::from(balise),
            texte: String::new(),
            id: String::new(),
            classes: Vec::new(),
            attrs: Vec::new(),
            parent,
            enfants: Vec::new(),
        }
    }
    pub fn est_texte(&self) -> bool {
        self.balise.is_empty()
    }
    pub fn attr(&self, nom: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == nom).map(|(_, v)| v.as_str())
    }
}

/// Feuille de style, dans l'ordre du document.
pub enum Source {
    Lien(String),
    Interne(String),
}

pub struct Dom {
    pub n: Vec<Noeud>,
    pub feuilles: Vec<Source>,
    /// Scripts classiques (pas les modules), dans l'ordre du document.
    pub scripts: Vec<Source>,
    pub titre: String,
}

const VIDES: [&str; 14] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

fn ferme_p(b: &str) -> bool {
    matches!(
        b,
        "address" | "article" | "aside" | "blockquote" | "details" | "div" | "dl" | "fieldset" | "figcaption" | "figure" | "footer" | "form"
            | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "header" | "hr" | "main" | "menu" | "nav" | "ol" | "p" | "pre" | "section" | "table" | "ul"
    )
}

impl Dom {
    pub fn ajouter(&mut self, parent: usize, mut n: Noeud) -> usize {
        n.parent = parent;
        let i = self.n.len();
        self.n.push(n);
        self.n[parent].enfants.push(i);
        i
    }

    fn ajouter_texte(&mut self, parent: usize, s: &str) {
        if s.is_empty() {
            return;
        }
        if let Some(&d) = self.n[parent].enfants.last() {
            if self.n[d].est_texte() {
                self.n[d].texte.push_str(s);
                return;
            }
        }
        let mut t = Noeud::nouveau("", parent);
        t.texte.push_str(s);
        self.ajouter(parent, t);
    }

    /// Ferme jusqu'au premier élément de `cible` rencontré, sans franchir `limites`.
    fn fermer(&self, pile: &mut Vec<usize>, cible: &[&str], limites: &[&str]) {
        for k in (1..pile.len()).rev() {
            let b = self.n[pile[k]].balise.as_str();
            if cible.contains(&b) {
                pile.truncate(k);
                return;
            }
            if limites.contains(&b) {
                return;
            }
        }
    }
}

fn chercher(h: &[u8], depuis: usize, motif: &[u8]) -> Option<usize> {
    if depuis >= h.len() {
        return None;
    }
    h[depuis..].windows(motif.len()).position(|w| w == motif).map(|p| depuis + p)
}

/// Fin d'un contenu brut (</style>, </script>…), insensible à la casse.
fn fin_brute(h: &[u8], depuis: usize, nom: &str) -> usize {
    let nb = nom.as_bytes();
    let mut i = depuis;
    while i + 2 + nb.len() <= h.len() {
        if h[i] == b'<' && h[i + 1] == b'/' && h[i + 2..i + 2 + nb.len()].eq_ignore_ascii_case(nb) {
            return i;
        }
        i += 1;
    }
    h.len()
}

fn lire_nom(h: &[u8], mut i: usize) -> (String, usize) {
    let mut s = String::new();
    while i < h.len() && !h[i].is_ascii_whitespace() && h[i] != b'>' && h[i] != b'/' {
        s.push(h[i].to_ascii_lowercase() as char);
        i += 1;
    }
    (s, i)
}

/// Entités HTML nommées ou numériques.
pub fn entite(e: &str) -> Option<&'static str> {
    Some(match e {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        "eacute" => "é",
        "egrave" => "è",
        "ecirc" => "ê",
        "euml" => "ë",
        "agrave" => "à",
        "acirc" => "â",
        "auml" => "ä",
        "ccedil" => "ç",
        "icirc" => "î",
        "iuml" => "ï",
        "ocirc" => "ô",
        "ouml" => "ö",
        "ucirc" => "û",
        "ugrave" => "ù",
        "uuml" => "ü",
        "Eacute" => "É",
        "Egrave" => "È",
        "Ecirc" => "Ê",
        "Agrave" => "À",
        "Ccedil" => "Ç",
        "Ocirc" => "Ô",
        "oelig" => "œ",
        "OElig" => "Œ",
        "laquo" => "«",
        "raquo" => "»",
        "hellip" => "…",
        "mdash" => "—",
        "ndash" => "–",
        "rsquo" => "’",
        "lsquo" => "‘",
        "ldquo" => "“",
        "rdquo" => "”",
        "bull" => "•",
        "middot" => "·",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "euro" => "€",
        "deg" => "°",
        "times" => "×",
        "divide" => "÷",
        "rarr" => "→",
        "larr" => "←",
        "uarr" => "↑",
        "darr" => "↓",
        "sect" => "§",
        "para" => "¶",
        "thinsp" | "ensp" | "emsp" => " ",
        "shy" | "zwj" | "zwnj" | "lrm" | "rlm" => "",
        _ => return None,
    })
}

/// Caractères Windows-1252 de 0x80 à 0x9F (pages mal déclarées).
fn cp1252(b: u8) -> char {
    match b {
        0x80 => '€',
        0x85 => '…',
        0x91 => '‘',
        0x92 => '’',
        0x93 => '“',
        0x94 => '”',
        0x95 => '•',
        0x96 => '–',
        0x97 => '—',
        0x9C => 'œ',
        0x8C => 'Œ',
        _ => b as char,
    }
}

/// Octets → texte : UTF-8 (repli Latin-1/Windows-1252), entités décodées si `entites`.
pub fn decoder(h: &[u8], out: &mut String, entites: bool) {
    let mut i = 0;
    let n = h.len();
    while i < n {
        let c = h[i];
        if c == b'&' && entites {
            let fin = h[i + 1..n.min(i + 34)].iter().position(|&x| x == b';');
            if let Some(p) = fin {
                let nom = core::str::from_utf8(&h[i + 1..i + 1 + p]).unwrap_or("");
                if let Some(s) = entite(nom) {
                    out.push_str(s);
                    i += p + 2;
                    continue;
                }
                if let Some(num) = nom.strip_prefix('#') {
                    let v = if let Some(x) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                        u32::from_str_radix(x, 16).ok()
                    } else {
                        num.parse().ok()
                    };
                    if let Some(ch) = v.and_then(char::from_u32) {
                        out.push(if (0x80..0xA0).contains(&(ch as u32)) { cp1252(ch as u8) } else { ch });
                        i += p + 2;
                        continue;
                    }
                }
            }
            out.push('&');
            i += 1;
            continue;
        }
        if c == b'\r' {
            i += 1;
            continue;
        }
        if c < 0x80 {
            out.push(c as char);
            i += 1;
            continue;
        }
        let l = match c {
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => 1,
        };
        match core::str::from_utf8(&h[i..n.min(i + l)]).ok().and_then(|s| s.chars().next()) {
            Some(ch) if l > 1 => {
                out.push(ch);
                i += l;
            }
            _ => {
                out.push(cp1252(c));
                i += 1;
            }
        }
    }
}

pub fn analyser(h: &[u8]) -> Dom {
    let mut d = Dom { n: vec![Noeud::nouveau("#document", 0)], feuilles: Vec::new(), scripts: Vec::new(), titre: String::new() };
    let mut pile: Vec<usize> = vec![0];
    let n = h.len();
    let mut i = 0;
    let mut tampon = String::new();
    while i < n {
        if h[i] == b'<' && i + 1 < n {
            let c = h[i + 1];
            if h[i..].starts_with(b"<!--") {
                i = chercher(h, i + 4, b"-->").map(|p| p + 3).unwrap_or(n);
                continue;
            }
            if c == b'!' || c == b'?' {
                i = chercher(h, i, b">").map(|p| p + 1).unwrap_or(n);
                continue;
            }
            if c == b'/' {
                let (nom, j) = lire_nom(h, i + 2);
                i = chercher(h, j, b">").map(|p| p + 1).unwrap_or(n);
                if !nom.is_empty() && nom != "body" && nom != "html" {
                    if let Some(k) = (1..pile.len()).rev().find(|&k| d.n[pile[k]].balise == nom) {
                        pile.truncate(k);
                    }
                }
                continue;
            }
            if c.is_ascii_alphabetic() {
                let (nom, mut j) = lire_nom(h, i + 1);
                let mut nd = Noeud::nouveau(&nom, 0);
                loop {
                    while j < n && (h[j].is_ascii_whitespace() || h[j] == b'/') {
                        j += 1;
                    }
                    if j >= n {
                        break;
                    }
                    if h[j] == b'>' {
                        j += 1;
                        break;
                    }
                    let deb = j;
                    while j < n && !h[j].is_ascii_whitespace() && h[j] != b'=' && h[j] != b'>' && h[j] != b'/' {
                        j += 1;
                    }
                    let k: String = h[deb..j].iter().map(|&b| b.to_ascii_lowercase() as char).collect();
                    while j < n && h[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    let mut v = String::new();
                    if j < n && h[j] == b'=' {
                        j += 1;
                        while j < n && h[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if j < n && (h[j] == b'"' || h[j] == b'\'') {
                            let q = h[j];
                            j += 1;
                            let d0 = j;
                            while j < n && h[j] != q {
                                j += 1;
                            }
                            decoder(&h[d0..j], &mut v, true);
                            j = (j + 1).min(n);
                        } else {
                            let d0 = j;
                            while j < n && !h[j].is_ascii_whitespace() && h[j] != b'>' {
                                j += 1;
                            }
                            decoder(&h[d0..j], &mut v, true);
                        }
                    }
                    if k.is_empty() {
                        j += 1;
                        continue;
                    }
                    if k == "id" {
                        nd.id = v.clone();
                    } else if k == "class" {
                        nd.classes = v.split_ascii_whitespace().map(String::from).collect();
                    }
                    if nd.attrs.len() < 32 && !nd.attrs.iter().any(|(a, _)| *a == k) {
                        nd.attrs.push((k, v));
                    }
                }
                i = j;
                let b = nom.as_str();
                if ferme_p(b) {
                    d.fermer(&mut pile, &["p"], &["table", "td", "th", "button", "caption", "html", "template", "object"]);
                }
                match b {
                    "body" => d.fermer(&mut pile, &["head"], &[]),
                    "li" => d.fermer(&mut pile, &["li"], &["ul", "ol", "menu", "table"]),
                    "dt" | "dd" => d.fermer(&mut pile, &["dt", "dd"], &["dl"]),
                    "tr" => d.fermer(&mut pile, &["tr"], &["table", "thead", "tbody", "tfoot"]),
                    "td" | "th" => d.fermer(&mut pile, &["td", "th"], &["tr", "table"]),
                    "thead" | "tbody" | "tfoot" => d.fermer(&mut pile, &["thead", "tbody", "tfoot"], &["table"]),
                    "option" => d.fermer(&mut pile, &["option"], &["select", "datalist"]),
                    "a" => d.fermer(&mut pile, &["a"], &["div", "li", "td", "section", "article"]),
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        if let Some(&t) = pile.last() {
                            if matches!(d.n[t].balise.as_str(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
                                pile.pop();
                            }
                        }
                    }
                    _ => {}
                }
                if b == "link" {
                    let rel = nd.attr("rel").unwrap_or("").to_ascii_lowercase();
                    let media = nd.attr("media").unwrap_or("").to_ascii_lowercase();
                    if rel.split_ascii_whitespace().any(|r| r == "stylesheet") && !rel.contains("alternate") && !media.contains("print") {
                        if let Some(href) = nd.attr("href") {
                            d.feuilles.push(Source::Lien(String::from(href)));
                        }
                    }
                }
                let brut = matches!(b, "script" | "style" | "title" | "textarea" | "svg" | "math" | "xmp" | "iframe" | "noembed" | "noframes" | "template");
                let vide = VIDES.contains(&b);
                let parent = *pile.last().unwrap();
                let script_js = b == "script" && {
                    let t = nd.attr("type").unwrap_or("").trim().to_ascii_lowercase();
                    t.is_empty() || t.contains("javascript") || t.contains("ecmascript")
                };
                let src = if script_js { nd.attr("src").map(String::from) } else { None };
                let idx = d.ajouter(parent, nd);
                if let Some(s) = src {
                    d.scripts.push(Source::Lien(s));
                }
                if brut {
                    let fin = fin_brute(h, i, b);
                    let contenu = &h[i..fin];
                    match b {
                        "style" => {
                            tampon.clear();
                            decoder(contenu, &mut tampon, false);
                            d.feuilles.push(Source::Interne(tampon.clone()));
                        }
                        "title" => {
                            let mut t = String::new();
                            decoder(contenu, &mut t, true);
                            if d.titre.is_empty() {
                                d.titre = String::from(t.trim());
                            }
                            d.ajouter_texte(idx, &t);
                        }
                        "script" if script_js && d.n[idx].attr("src").is_none() => {
                            tampon.clear();
                            decoder(contenu, &mut tampon, false);
                            d.scripts.push(Source::Interne(tampon.clone()));
                        }
                        "textarea" => {
                            tampon.clear();
                            decoder(contenu, &mut tampon, true);
                            let t = tampon.clone();
                            d.ajouter_texte(idx, &t);
                        }
                        _ => {}
                    }
                    i = chercher(h, fin, b">").map(|p| p + 1).unwrap_or(n);
                    continue;
                }
                if !vide {
                    pile.push(idx);
                }
                continue;
            }
        }
        // texte jusqu'à la prochaine balise
        let deb = i;
        i += 1;
        while i < n && h[i] != b'<' {
            i += 1;
        }
        tampon.clear();
        decoder(&h[deb..i], &mut tampon, true);
        let parent = *pile.last().unwrap();
        let t = core::mem::take(&mut tampon);
        d.ajouter_texte(parent, &t);
        tampon = t;
    }
    d
}
