//! Compilation des programmes utilisateur.
//! - chemin du script d'édition de liens ;
//! - atlas de polices : chaque caractère utile est pré-rendu (256 niveaux de
//!   lissage) sur la machine de compilation, pour que R OS n'ait qu'à mélanger
//!   des pixels, en arithmétique entière.
use std::fmt::Write as _;

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let out = std::env::var("OUT_DIR").unwrap();
    println!("cargo:rustc-link-search={dir}");
    println!("cargo:rerun-if-changed=linker.ld");
    println!("cargo:rerun-if-changed=polices");

    let mut jeu: Vec<char> = (0x20u32..0x7F).chain(0xA0..0x100).filter_map(char::from_u32).collect();
    jeu.extend("€—–…«»’‘“”•→←↑↓✓·×÷−❯œŒŸ▾◦▪↗™".chars());
    jeu.sort();
    jeu.dedup();

    let polices = [
        ("UI", "Inter-Regular.otf", 15.0f32),
        ("UI_GRAS", "Inter-SemiBold.otf", 15.0),
        ("TITRE", "Inter-Bold.otf", 22.0),
        ("PETIT", "Inter-Regular.otf", 12.5),
        ("MONO", "JetBrainsMono-Regular.ttf", 15.0),
        // tailles supplémentaires pour les pages web (CSS)
        ("R18", "Inter-Regular.otf", 18.0),
        ("R22", "Inter-Regular.otf", 22.0),
        ("R13", "Inter-Regular.otf", 13.5),
        ("R28", "Inter-Regular.otf", 28.0),
        ("R36", "Inter-Regular.otf", 36.0),
        ("B13", "Inter-SemiBold.otf", 13.0),
        ("B48", "Inter-Bold.otf", 48.0),
        ("B18", "Inter-SemiBold.otf", 18.0),
        ("B28", "Inter-Bold.otf", 28.0),
        ("B36", "Inter-Bold.otf", 36.0),
        ("MONO13", "JetBrainsMono-Regular.ttf", 13.0),
    ];
    let mut code = String::new();
    for (nom, fichier, taille) in polices {
        let octets = std::fs::read(format!("{dir}/polices/{fichier}")).expect("police");
        let f = fontdue::Font::from_bytes(octets, fontdue::FontSettings { scale: taille, ..Default::default() }).expect("lecture police");
        let lm = f.horizontal_line_metrics(taille).unwrap();
        let mut data: Vec<u8> = Vec::new();
        let mut table = String::new();
        for &c in &jeu {
            if f.lookup_glyph_index(c) == 0 && c != ' ' {
                continue;
            }
            let (m, bmp) = f.rasterize(c, taille);
            let off = data.len();
            data.extend_from_slice(&bmp);
            let _ = write!(
                table,
                "({:?}, Glyphe {{ l: {}, h: {}, x: {}, y: {}, avance: {}, off: {} }}),",
                c, m.width, m.height, m.xmin, m.ymin, (m.advance_width * 64.0).round() as i32, off
            );
        }
        std::fs::write(format!("{out}/{nom}.bin"), &data).unwrap();
        let _ = writeln!(
            code,
            "pub static {nom}: Police = Police {{ montee: {}, hauteur_ligne: {}, glyphes: &[{}], data: include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{nom}.bin\")) }};",
            lm.ascent.round() as i32,
            lm.new_line_size.round() as i32,
            table
        );
    }
    std::fs::write(format!("{out}/polices.rs"), code).unwrap();
}
