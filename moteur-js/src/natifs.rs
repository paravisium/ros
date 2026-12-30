//! Primitives DOM natives (objet `__dom`), sur l'arbre du navigateur
//! (`dom.rs`) ; la couche JavaScript (`prelude.js`) construit dessus
//! `document`, les éléments, les événements…

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{js_string, Context, JsArgs, JsNativeError, JsResult, JsString, JsValue, NativeFunction};

use crate::css;
use crate::dom::{self, Dom, Noeud};

struct Etat {
    d: Dom,
    detache: Vec<bool>,
}

static mut ETAT: Option<Etat> = None;
static mut JOURNAL: String = String::new();

fn etat() -> &'static mut Etat {
    unsafe { (*core::ptr::addr_of_mut!(ETAT)).as_mut().unwrap() }
}

pub fn journal(s: &str) {
    let j = unsafe { &mut *core::ptr::addr_of_mut!(JOURNAL) };
    if j.len() < 64 * 1024 {
        j.push_str(s.trim_end());
        j.push('\n');
    }
}

pub fn vider_journal() -> String {
    core::mem::take(unsafe { &mut *core::ptr::addr_of_mut!(JOURNAL) })
}

pub fn nouveau_document(d: Dom) {
    let n = d.n.len();
    unsafe { *core::ptr::addr_of_mut!(ETAT) = Some(Etat { d, detache: vec![false; n] }) };
}

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

fn id(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<usize> {
    let v = args.get_or_undefined(i).to_number(ctx)?;
    let e = etat();
    if v < 0.0 || v as usize >= e.d.n.len() || v.is_nan() {
        return Err(JsNativeError::typ().with_message("nœud inconnu").into());
    }
    Ok(v as usize)
}

fn texte(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    Ok(args.get_or_undefined(i).to_string(ctx)?.to_std_string_escaped())
}

fn chaine(s: &str) -> JsValue {
    JsValue::from(JsString::from(s))
}

fn liste(v: Vec<usize>, ctx: &mut Context) -> JsValue {
    JsArray::from_iter(v.into_iter().map(|x| JsValue::from(x as i32)), ctx).into()
}

// ---------------------------------------------------------------------------
// Opérations sur l'arbre
// ---------------------------------------------------------------------------

fn texte_contenu(d: &Dom, n: usize, out: &mut String) {
    let nd = &d.n[n];
    if nd.est_texte() {
        out.push_str(&nd.texte);
        return;
    }
    for &c in &nd.enfants {
        texte_contenu(d, c, out);
    }
}

fn retirer(e: &mut Etat, n: usize) {
    if n == 0 {
        return;
    }
    let p = e.d.n[n].parent;
    if !e.detache[n] {
        e.d.n[p].enfants.retain(|&x| x != n);
    }
    e.detache[n] = true;
    e.d.n[n].parent = 0;
}

fn creer(e: &mut Etat, balise: &str) -> usize {
    e.d.n.push(Noeud::nouveau(balise, 0));
    e.detache.push(true);
    e.d.n.len() - 1
}

fn inserer(e: &mut Etat, p: usize, c: usize, avant: Option<usize>) -> JsResult<()> {
    if e.d.n[c].balise == "#fragment" {
        let enf = core::mem::take(&mut e.d.n[c].enfants);
        for x in enf {
            e.detache[x] = true;
            inserer(e, p, x, avant)?;
        }
        return Ok(());
    }
    // pas de cycle : `c` ne doit pas être un ancêtre de `p`
    let mut a = p;
    loop {
        if a == c {
            return Err(JsNativeError::typ().with_message("insertion impossible (cycle)").into());
        }
        if a == 0 || e.detache[a] {
            break;
        }
        a = e.d.n[a].parent;
    }
    retirer(e, c);
    let pos = avant.and_then(|r| e.d.n[p].enfants.iter().position(|&x| x == r)).unwrap_or(e.d.n[p].enfants.len());
    e.d.n[p].enfants.insert(pos, c);
    e.d.n[c].parent = p;
    e.detache[c] = false;
    Ok(())
}

fn greffer(e: &mut Etat, f: &Dom, i: usize) -> usize {
    let s = &f.n[i];
    let k = creer(e, &s.balise);
    {
        let n = &mut e.d.n[k];
        n.texte = s.texte.clone();
        n.id = s.id.clone();
        n.classes = s.classes.clone();
        n.attrs = s.attrs.clone();
    }
    for &c in &s.enfants {
        let x = greffer(e, f, c);
        e.d.n[k].enfants.push(x);
        e.d.n[x].parent = k;
        e.detache[x] = false;
    }
    k
}

fn cloner(e: &mut Etat, n: usize, profond: bool) -> usize {
    let s = &e.d.n[n];
    let (b, t, i, cl, at) = (s.balise.clone(), s.texte.clone(), s.id.clone(), s.classes.clone(), s.attrs.clone());
    let enf = s.enfants.clone();
    let k = creer(e, &b);
    {
        let x = &mut e.d.n[k];
        x.texte = t;
        x.id = i;
        x.classes = cl;
        x.attrs = at;
    }
    if profond {
        for c in enf {
            let x = cloner(e, c, true);
            e.d.n[k].enfants.push(x);
            e.d.n[x].parent = k;
            e.detache[x] = false;
        }
    }
    k
}

const VIDES: [&str; 14] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

fn echapper(s: &str, attr: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' if !attr => out.push_str("&lt;"),
            '>' if !attr => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            _ => out.push(c),
        }
    }
}

fn serialiser(d: &Dom, n: usize, out: &mut String) {
    let nd = &d.n[n];
    if nd.est_texte() {
        echapper(&nd.texte, false, out);
        return;
    }
    let virtuel = nd.balise.starts_with('#');
    if !virtuel {
        out.push('<');
        out.push_str(&nd.balise);
        for (k, v) in &nd.attrs {
            out.push(' ');
            out.push_str(k);
            out.push_str("=\"");
            echapper(v, true, out);
            out.push('"');
        }
        out.push('>');
        if VIDES.contains(&nd.balise.as_str()) {
            return;
        }
    }
    for &c in &nd.enfants {
        serialiser(d, c, out);
    }
    if !virtuel {
        out.push_str("</");
        out.push_str(&nd.balise);
        out.push('>');
    }
}

pub fn serialiser_document() -> String {
    let e = etat();
    let mut s = String::from("<!DOCTYPE html>");
    for &c in &e.d.n[0].enfants.clone() {
        serialiser(&e.d, c, &mut s);
    }
    s
}

fn descendants(d: &Dom, n: usize, out: &mut Vec<usize>) {
    for &c in &d.n[n].enfants {
        if !d.n[c].est_texte() {
            out.push(c);
        }
        descendants(d, c, out);
    }
}

fn poser_attr(n: &mut Noeud, k: &str, v: &str) {
    if k == "id" {
        n.id = String::from(v);
    } else if k == "class" {
        n.classes = v.split_ascii_whitespace().map(String::from).collect();
    }
    if let Some(x) = n.attrs.iter_mut().find(|(a, _)| a == k) {
        x.1 = String::from(v);
    } else {
        n.attrs.push((String::from(k), String::from(v)));
    }
}

// ---------------------------------------------------------------------------
// Fonctions exposées
// ---------------------------------------------------------------------------

type R = JsResult<JsValue>;

fn f_type(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let b = &etat().d.n[n].balise;
    Ok(JsValue::from(if b.is_empty() {
        3
    } else if n == 0 {
        9
    } else if b == "#fragment" {
        11
    } else {
        1
    }))
}
fn f_balise(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    Ok(chaine(&etat().d.n[n].balise))
}
fn f_parent(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let e = etat();
    Ok(JsValue::from(if n == 0 || e.detache[n] { -1 } else { e.d.n[n].parent as i32 }))
}
fn f_enfants(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let v = etat().d.n[n].enfants.clone();
    Ok(liste(v, c))
}
fn f_connecte(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let mut n = id(a, 0, c)?;
    let e = etat();
    while n != 0 {
        if e.detache[n] {
            return Ok(JsValue::from(false));
        }
        n = e.d.n[n].parent;
    }
    Ok(JsValue::from(true))
}
fn f_texte(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let mut s = String::new();
    texte_contenu(&etat().d, n, &mut s);
    Ok(chaine(&s))
}
fn f_poser_texte(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let t = texte(a, 1, c)?;
    let e = etat();
    if e.d.n[n].est_texte() {
        e.d.n[n].texte = t;
        return Ok(JsValue::undefined());
    }
    for x in e.d.n[n].enfants.clone() {
        retirer(e, x);
    }
    if !t.is_empty() {
        let k = creer(e, "");
        e.d.n[k].texte = t;
        inserer(e, n, k, None)?;
    }
    Ok(JsValue::undefined())
}
fn f_attr(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let k = texte(a, 1, c)?.to_ascii_lowercase();
    Ok(match etat().d.n[n].attr(&k) {
        Some(v) => chaine(v),
        None => JsValue::null(),
    })
}
fn f_poser_attr(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let k = texte(a, 1, c)?.to_ascii_lowercase();
    let v = texte(a, 2, c)?;
    poser_attr(&mut etat().d.n[n], &k, &v);
    Ok(JsValue::undefined())
}
fn f_retirer_attr(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let k = texte(a, 1, c)?.to_ascii_lowercase();
    let nd = &mut etat().d.n[n];
    nd.attrs.retain(|(x, _)| *x != k);
    if k == "id" {
        nd.id.clear();
    } else if k == "class" {
        nd.classes.clear();
    }
    Ok(JsValue::undefined())
}
fn f_noms_attrs(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let noms: Vec<JsValue> = etat().d.n[n].attrs.iter().map(|(k, _)| chaine(k)).collect();
    Ok(JsArray::from_iter(noms, c).into())
}
fn f_creer(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let t = texte(a, 0, c)?.to_ascii_lowercase();
    Ok(JsValue::from(creer(etat(), &t) as i32))
}
fn f_creer_texte(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let t = texte(a, 0, c)?;
    let e = etat();
    let k = creer(e, "");
    e.d.n[k].texte = t;
    Ok(JsValue::from(k as i32))
}
fn f_inserer(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let p = id(a, 0, c)?;
    let x = id(a, 1, c)?;
    let avant = a.get_or_undefined(2).to_number(c)?;
    let avant = if avant >= 0.0 { Some(avant as usize) } else { None };
    inserer(etat(), p, x, avant)?;
    Ok(JsValue::undefined())
}
fn f_retirer(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    retirer(etat(), n);
    Ok(JsValue::undefined())
}
fn f_analyser(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let h = texte(a, 0, c)?;
    let f = dom::analyser(h.as_bytes());
    let e = etat();
    let racines: Vec<usize> = f.n[0].enfants.iter().map(|&r| greffer(e, &f, r)).collect();
    Ok(liste(racines, c))
}
fn f_serialiser(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let interne = a.get_or_undefined(1).to_boolean();
    let d = &etat().d;
    let mut s = String::new();
    if interne {
        for &x in &d.n[n].enfants {
            serialiser(d, x, &mut s);
        }
    } else {
        serialiser(d, n, &mut s);
    }
    Ok(chaine(&s))
}
fn f_selection(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let sel = texte(a, 1, c)?;
    let tous = a.get_or_undefined(2).to_boolean();
    let sels = css::selecteurs(&sel);
    if sels.is_empty() {
        return Err(JsNativeError::syntax().with_message(format!("sélecteur invalide : {}", sel)).into());
    }
    let d = &etat().d;
    let mut cand = Vec::new();
    descendants(d, n, &mut cand);
    let mut r = Vec::new();
    for x in cand {
        if sels.iter().any(|s| css::correspond(d, s, x)) {
            r.push(x);
            if !tous {
                break;
            }
        }
    }
    Ok(liste(r, c))
}
fn f_correspond(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let sel = texte(a, 1, c)?;
    let d = &etat().d;
    Ok(JsValue::from(!d.n[n].est_texte() && css::selecteurs(&sel).iter().any(|s| css::correspond(d, s, n))))
}
fn f_par_id(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let cle = texte(a, 0, c)?;
    let d = &etat().d;
    let mut cand = Vec::new();
    descendants(d, 0, &mut cand);
    Ok(JsValue::from(cand.into_iter().find(|&x| d.n[x].id == cle).map(|x| x as i32).unwrap_or(-1)))
}
fn f_cloner(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let n = id(a, 0, c)?;
    let p = a.get_or_undefined(1).to_boolean();
    Ok(JsValue::from(cloner(etat(), n, p) as i32))
}
fn f_journal(_: &JsValue, a: &[JsValue], c: &mut Context) -> R {
    let t = texte(a, 0, c)?;
    journal(&t);
    Ok(JsValue::undefined())
}

pub fn enregistrer(ctx: &mut Context, url: &str, largeur: u32, hauteur: u32) {
    let mut o = ObjectInitializer::new(ctx);
    let fonctions: [(&str, fn(&JsValue, &[JsValue], &mut Context) -> R, usize); 21] = [
        ("type", f_type, 1),
        ("balise", f_balise, 1),
        ("parent", f_parent, 1),
        ("enfants", f_enfants, 1),
        ("connecte", f_connecte, 1),
        ("texte", f_texte, 1),
        ("poserTexte", f_poser_texte, 2),
        ("attr", f_attr, 2),
        ("poserAttr", f_poser_attr, 3),
        ("retirerAttr", f_retirer_attr, 2),
        ("nomsAttrs", f_noms_attrs, 1),
        ("creer", f_creer, 1),
        ("creerTexte", f_creer_texte, 1),
        ("inserer", f_inserer, 3),
        ("retirer", f_retirer, 1),
        ("analyser", f_analyser, 1),
        ("serialiser", f_serialiser, 2),
        ("selection", f_selection, 3),
        ("correspond", f_correspond, 2),
        ("parId", f_par_id, 1),
        ("cloner", f_cloner, 2),
    ];
    for (nom, f, n) in fonctions {
        o.function(NativeFunction::from_fn_ptr(f), JsString::from(nom), n);
    }
    o.function(NativeFunction::from_fn_ptr(f_journal), js_string!("journal"), 1);
    o.property(js_string!("url"), chaine(url), Attribute::all());
    o.property(js_string!("largeur"), JsValue::from(largeur as i32), Attribute::all());
    o.property(js_string!("hauteur"), JsValue::from(hauteur as i32), Attribute::all());
    let obj = o.build();
    let _ = ctx.register_global_property(js_string!("__dom"), obj, Attribute::all());
}
