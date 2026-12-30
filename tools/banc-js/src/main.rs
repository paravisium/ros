//! banc-js <page.html> [clic <id>]…
extern crate alloc;
#[allow(dead_code)]
#[path = "../../../navigateur/src/css.rs"]
mod css;
#[allow(dead_code)]
#[path = "../../../navigateur/src/dom.rs"]
mod dom;
#[path = "../../../moteur-js/src/natifs.rs"]
mod natifs;

use boa_engine::{Context, Source};

fn executer(ctx: &mut Context, code: &str, nom: &str) -> Option<boa_engine::JsValue> {
    match ctx.eval(Source::from_bytes(code)) {
        Ok(v) => { let _ = ctx.run_jobs(); Some(v) }
        Err(e) => { natifs::journal(&format!("[erreur] {} : {}", nom, e)); None }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let html = if a[1].starts_with("http") { std::process::Command::new("curl").args(["-sL", &a[1]]).output().unwrap().stdout } else { std::fs::read(&a[1]).unwrap() };
    let d = dom::analyser(&html);
    let base = a.iter().position(|x| x == "--base").map(|i| a[i + 1].clone()).unwrap_or_default();
    let scripts: Vec<String> = d.scripts.iter().filter_map(|s| match s {
        dom::Source::Interne(t) => Some(t.clone()),
        dom::Source::Lien(h) => {
            let u = if h.starts_with("http") { h.clone() } else if h.starts_with("//") { format!("https:{}", h) } else if h.starts_with('/') { format!("{}{}", base, h) } else { format!("{}/{}", base, h) };
            let o = std::process::Command::new("curl").args(["-sL", &u]).output().ok()?;
            eprintln!("script {} ({} o)", u, o.stdout.len());
            Some(String::from_utf8_lossy(&o.stdout).into_owned())
        }
    }).collect();
    natifs::nouveau_document(d);
    let mut ctx = Context::default();
    natifs::enregistrer(&mut ctx, "https://exemple.org/page", 1000, 700);
    executer(&mut ctx, include_str!("../../../moteur-js/src/prelude.js"), "prélude");
    for (k, s) in scripts.iter().enumerate() { executer(&mut ctx, s, &format!("script {}", k + 1)); }
    executer(&mut ctx, "__ros_fin_chargement()", "chargement");
    let t0 = std::time::Instant::now();
    let mut i = 2;
    while i + 1 < a.len() {
        if a[i] == "clic" {
            let r = executer(&mut ctx, &format!("__ros_evenement('click', {})", a[i + 1]), "clic");
            executer(&mut ctx, "__ros_minuteurs(400)", "minuteurs");
            println!("clic {} → empêché {:?}", a[i + 1], r.map(|v| v.to_boolean()));
        }
        i += 2;
    }
    executer(&mut ctx, "__ros_marquer()", "marquage");
    println!("{}", natifs::serialiser_document());
    println!("--- console\n{}", natifs::vider_journal());
    eprintln!("durée après chargement : {:?}", t0.elapsed());
}
