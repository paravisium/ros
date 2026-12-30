//! Navigateur de R OS — première version (HTTP).
//!
//! Poignées : 0 = zone de fenêtre, 1 = client réseau (TCP sortant + DNS).
//! Pas de fichiers, pas d'écran, pas d'autres fenêtres.
//!
//! Vie privée (dans l'esprit de Mullvad Browser) : aucun cookie, JavaScript
//! désactivé par défaut, aucun référent, agent utilisateur générique pour
//! tous. HTTPS : rustls (TLS 1.3 / 1.2), chaîne de certificats et nom du site
//! vérifiés avec les autorités racines de Mozilla ; un certificat invalide
//! bloque la page, sans possibilité de passer outre.

#![no_std]
#![no_main]

extern crate alloc;

mod adresse;
mod css;
mod dom;
mod images;
mod maths;
mod mise_en_page;
mod style;

use alloc::format;
use images::{decoder, decoder_data, est_image, url_image, Catalogue, MAX_IMAGES};
use mise_en_page::{mettre_en_page_images, Cmd, Rendu, Visuels, POLICES};

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use rustls::client::{ClientConfig, UnbufferedClientConnection};
use rustls::pki_types::{ServerName, UnixTime};
use rustls::unbuffered::{ConnectionState, UnbufferedStatus};

use ros_user::fenetre::{Fenetre, EV_CLIC, EV_FERMER, EV_MOLETTE, EV_TAILLE};
use alloc::vec::Vec;
use ros_user::police::{PETIT, TITRE, UI, UI_GRAS};
use ros_user::{self as sys, syscall, EV_KEY};

const ZONE: u64 = 0;
const RESEAU: u64 = 1;
/// Zone d'échange avec le moteur JavaScript isolé.
const ZONE_JS: u64 = 2;
const JS_L: i32 = 44; // largeur du bouton « JS »

const SYS_TCP_RECV: u64 = 24;
const SYS_TCP_SEND: u64 = 25;
const SYS_TCP_CLOSE: u64 = 26;
const SYS_DNS: u64 = 27;
const SYS_TCP_CONNECT: u64 = 28;
const SYS_TEMPS_UNIX: u64 = 29;

// ---------------------------------------------------------------------------
// Mémoire dynamique (rustls en a besoin) et aléa matériel
// ---------------------------------------------------------------------------

#[global_allocator]
static TAS: linked_list_allocator::LockedHeap = linked_list_allocator::LockedHeap::empty();
const TAILLE_TAS: usize = 96 << 20;

fn tas_libre() -> usize {
    TAS.lock().free()
}

fn alea(buf: &mut [u8]) -> Result<(), getrandom::Error> {
    for c in buf.chunks_mut(8) {
        let v = sys::random_u64().to_le_bytes();
        c.copy_from_slice(&v[..c.len()]);
    }
    Ok(())
}
getrandom::register_custom_getrandom!(alea);

#[derive(Debug)]
struct Horloge;
impl rustls::time_provider::TimeProvider for Horloge {
    fn current_time(&self) -> Option<UnixTime> {
        let s = syscall(SYS_TEMPS_UNIX, 0, 0, 0, 0);
        (s > 1_700_000_000).then(|| UnixTime::since_unix_epoch(core::time::Duration::from_secs(s as u64)))
    }
}

static mut CONFIG_TLS: Option<Arc<ClientConfig>> = None;

fn config_tls() -> Arc<ClientConfig> {
    unsafe {
        let c = &mut *core::ptr::addr_of_mut!(CONFIG_TLS);
        if c.is_none() {
            let racines = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let cfg = ClientConfig::builder_with_details(Arc::new(rustls_rustcrypto::provider()), Arc::new(Horloge))
                .with_safe_default_protocol_versions()
                .expect("versions TLS")
                .with_root_certificates(racines)
                .with_no_client_auth();
            *c = Some(Arc::new(cfg));
        }
        c.clone().unwrap()
    }
}

fn tcp_envoyer(c: u64, d: &[u8]) -> bool {
    syscall(SYS_TCP_SEND, RESEAU, c, d.as_ptr() as u64, d.len() as u64) >= 0
}

fn tcp_recevoir(c: u64, d: &mut [u8]) -> usize {
    let r = syscall(SYS_TCP_RECV, RESEAU, c, d.as_mut_ptr() as u64, d.len() as u64);
    if r < 0 { 0 } else { r as usize }
}

/// Échange HTTPS : poignée de main TLS (certificat vérifié), envoi de la requête,
/// réception de la réponse déchiffrée dans `page`. Renvoie la taille reçue.
fn echange_tls(c: u64, hote: &str, requete: &[u8], page: &mut [u8]) -> Result<usize, &'static str> {
    let nom = ServerName::try_from(String::from(hote)).map_err(|_| "nom de site invalide")?;
    let mut conn = UnbufferedClientConnection::new(config_tls(), nom).map_err(|_| "TLS : initialisation impossible")?;
    let mut entree = vec![0u8; 128 * 1024];
    let mut entree_n = 0usize;
    let mut sortie = vec![0u8; 64 * 1024];
    let mut sortie_n = 0usize;
    let mut envoye = false;
    let mut recu = 0usize;
    loop {
        let UnbufferedStatus { mut discard, state } = conn.process_tls_records(&mut entree[..entree_n]);
        match state.map_err(|e| erreur_tls(&e))? {
            ConnectionState::EncodeTlsData(mut s) => {
                let n = s.encode(&mut sortie[sortie_n..]).map_err(|_| "TLS : tampon trop petit")?;
                sortie_n += n;
            }
            ConnectionState::TransmitTlsData(s) => {
                if !tcp_envoyer(c, &sortie[..sortie_n]) {
                    return Err("connexion coupée");
                }
                sortie_n = 0;
                s.done();
            }
            ConnectionState::BlockedHandshake => {
                let n = tcp_recevoir(c, &mut entree[entree_n..]);
                if n == 0 {
                    return Err("TLS : le serveur a fermé la connexion");
                }
                entree_n += n;
            }
            ConnectionState::WriteTraffic(mut w) => {
                if !envoye {
                    let n = w.encrypt(requete, &mut sortie).map_err(|_| "TLS : chiffrement impossible")?;
                    if !tcp_envoyer(c, &sortie[..n]) {
                        return Err("connexion coupée");
                    }
                    envoye = true;
                } else {
                    let n = tcp_recevoir(c, &mut entree[entree_n..]);
                    if n == 0 {
                        break; // fin de la réponse
                    }
                    entree_n += n;
                }
            }
            ConnectionState::ReadTraffic(mut r) => {
                while let Some(rec) = r.next_record() {
                    let rec = rec.map_err(|e| erreur_tls(&e))?;
                    discard += rec.discard;
                    let k = rec.payload.len().min(page.len() - recu);
                    page[recu..recu + k].copy_from_slice(&rec.payload[..k]);
                    recu += k;
                }
            }
            ConnectionState::PeerClosed | ConnectionState::Closed => break,
            _ => break,
        }
        if discard > 0 {
            entree.copy_within(discard..entree_n, 0);
            entree_n -= discard;
        }
        if recu >= page.len() {
            break;
        }
    }
    Ok(recu)
}

/// Message clair pour les erreurs TLS qui comptent (certificat surtout).
fn erreur_tls(e: &rustls::Error) -> &'static str {
    use rustls::{CertificateError, Error};
    match e {
        Error::InvalidCertificate(CertificateError::Expired) => "certificat expiré : page bloquée",
        Error::InvalidCertificate(CertificateError::NotValidYet) => "certificat pas encore valide : page bloquée",
        Error::InvalidCertificate(CertificateError::UnknownIssuer) => "certificat d'une autorité inconnue : page bloquée",
        Error::InvalidCertificate(CertificateError::NotValidForName) | Error::InvalidCertificate(CertificateError::NotValidForNameContext { .. }) => {
            "certificat d'un autre site : page bloquée"
        }
        Error::InvalidCertificate(_) => "certificat invalide : page bloquée",
        Error::PeerIncompatible(_) => "TLS : serveur incompatible",
        Error::AlertReceived(_) => "TLS : alerte du serveur",
        _ => "TLS : erreur de protocole",
    }
}

const L_INIT: i32 = 1000;
const H_INIT: i32 = 680;
const BARRE_H: i32 = 52;
/// Début du champ d'adresse (après les boutons ← → ↻).
const CHAMP_X: i32 = 132;
const DEFIL_L: i32 = 12; // largeur de la barre de défilement

const FOND: u32 = 0x1C1C1E;
const BARRE: u32 = 0x2C2C2E;
const CHAMP: u32 = 0x3A3A3C;
const TEXTE: u32 = 0xF2F2F7;
const DOUX: u32 = 0x8E8E93;
const ACCENT: u32 = 0x30D158;

const PAGE_MAX: usize = 2 << 20; // 2 Mio de HTML
const HAUT: char = '\u{E001}';
const BAS: char = '\u{E002}';
const PAGE_HAUT: char = '\u{E003}';
const PAGE_BAS: char = '\u{E004}';

// ---------------------------------------------------------------------------
// Réseau : DNS + HTTP/1.1
// ---------------------------------------------------------------------------

fn dns(nom: &str) -> Option<[u8; 4]> {
    let r = syscall(SYS_DNS, RESEAU, nom.as_ptr() as u64, nom.len() as u64, 0);
    if r < 0 { None } else { Some((r as u32).to_be_bytes()) }
}

struct Url<'a> {
    https: bool,
    hote: &'a str,
    port: u16,
    chemin: &'a str,
}

fn analyser_url(u: &str) -> Option<Url<'_>> {
    let (https, reste) = if let Some(r) = u.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = u.strip_prefix("http://") {
        (false, r)
    } else {
        (false, u)
    };
    let reste = reste.split('#').next()?;
    let (hp, chemin) = match reste.find('/') {
        Some(i) => (&reste[..i], &reste[i..]),
        None => (reste, "/"),
    };
    let (hote, port) = match hp.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (hp, if https { 443 } else { 80 }),
    };
    if hote.is_empty() {
        return None;
    }
    Some(Url { https, hote, port, chemin })
}

/// Télécharge une page (HTTP en clair). Résultat dans `page` ; renvoie
/// (code HTTP, taille, éventuelle redirection).
fn telecharger(u: &Url, page: &mut [u8], redir: &mut [u8; 512]) -> Result<(u32, usize, usize), &'static str> {
    let ip = dns(u.hote).ok_or("nom de domaine introuvable (DNS)")?;
    let c = syscall(SYS_TCP_CONNECT, RESEAU, u32::from_be_bytes(ip) as u64, u.port as u64, 0);
    if c < 0 {
        return Err("connexion impossible");
    }
    let c = c as u64;
    let mut req = [0u8; 1024];
    let mut w = ros_user::cmd::Tampon::new(&mut req);
    let _ = core::fmt::Write::write_fmt(
        &mut w,
        format_args!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Mozilla/5.0 (R OS) Navigateur/0.1\r\nAccept: text/html,text/css,*/*;q=0.8\r\nAccept-Language: fr, en\r\nConnection: close\r\n\r\n",
            u.chemin, u.hote
        ),
    );
    let n = w.len();
    let mut total = 0;
    if u.https {
        let r = echange_tls(c, u.hote, &req[..n], page);
        syscall(SYS_TCP_CLOSE, RESEAU, c, 0, 0);
        total = r?;
    } else {
        syscall(SYS_TCP_SEND, RESEAU, c, req.as_ptr() as u64, n as u64);
        loop {
            if total >= page.len() {
                break;
            }
            let r = syscall(SYS_TCP_RECV, RESEAU, c, page[total..].as_mut_ptr() as u64, (page.len() - total) as u64);
            if r <= 0 {
                break;
            }
            total += r as usize;
        }
        syscall(SYS_TCP_CLOSE, RESEAU, c, 0, 0);
    }
    // En-têtes
    let fin = page[..total].windows(4).position(|x| x == b"\r\n\r\n").ok_or("réponse HTTP invalide")?;
    let entetes = core::str::from_utf8(&page[..fin]).unwrap_or("");
    let code: u32 = entetes.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut redir_n = 0;
    let mut chunked = false;
    for l in entetes.lines() {
        let low_k = l.split(':').next().unwrap_or("");
        if low_k.eq_ignore_ascii_case("location") {
            let v = l[l.find(':').unwrap() + 1..].trim();
            redir_n = v.len().min(511);
            redir[..redir_n].copy_from_slice(&v.as_bytes()[..redir_n]);
        }
        if low_k.eq_ignore_ascii_case("transfer-encoding") && l.to_ascii_lowercase_contains("chunked") {
            chunked = true;
        }
    }
    // Corps (déplacé au début du tampon)
    let corps = fin + 4;
    page.copy_within(corps..total, 0);
    let mut taille = total - corps;
    if chunked {
        taille = dechunker(&mut page[..taille]);
    }
    Ok((code, taille, redir_n))
}

trait Contient {
    fn to_ascii_lowercase_contains(&self, m: &str) -> bool;
}
impl Contient for str {
    fn to_ascii_lowercase_contains(&self, m: &str) -> bool {
        self.as_bytes().windows(m.len()).any(|w| w.eq_ignore_ascii_case(m.as_bytes()))
    }
}

/// Décode « Transfer-Encoding: chunked » sur place.
fn dechunker(b: &mut [u8]) -> usize {
    let (mut lu, mut ecrit) = (0, 0);
    while lu < b.len() {
        let Some(fl) = b[lu..].windows(2).position(|x| x == b"\r\n") else { break };
        let ligne = core::str::from_utf8(&b[lu..lu + fl]).unwrap_or("0");
        let n = usize::from_str_radix(ligne.split(';').next().unwrap_or("0").trim(), 16).unwrap_or(0);
        lu += fl + 2;
        if n == 0 || lu + n > b.len() {
            break;
        }
        b.copy_within(lu..lu + n, ecrit);
        ecrit += n;
        lu += n + 2;
    }
    ecrit
}

// ---------------------------------------------------------------------------
// Application
// ---------------------------------------------------------------------------

const UA: &str = include_str!("ua.css");

/// Résout un lien relatif par rapport à l'adresse de la page.
fn resoudre(base: &str, c: &str) -> Option<String> {
    let c = c.trim();
    let (schema, reste) = base.split_once("://").unwrap_or(("http", base));
    let hote = reste.split('/').next().unwrap_or("");
    if c.starts_with("http://") || c.starts_with("https://") {
        return Some(String::from(c));
    }
    if c.starts_with('#') || c.starts_with("javascript:") || c.starts_with("mailto:") || c.starts_with("data:") || c.starts_with("tel:") {
        return None;
    }
    if let Some(r) = c.strip_prefix("//") {
        return Some(format!("{}://{}", schema, r));
    }
    if c.starts_with('/') {
        return Some(format!("{}://{}{}", schema, hote, c));
    }
    if c.starts_with('?') {
        let chemin = base.split(['?', '#']).next().unwrap_or(base);
        let barre = if reste.contains('/') { "" } else { "/" };
        return Some(format!("{chemin}{barre}{c}"));
    }
    // relatif au dossier courant (sans requête ni ancre)
    let chemin = reste.split(['?', '#']).next().unwrap_or(reste);
    let dossier = match chemin.rfind('/') {
        Some(p) if p >= hote.len() => &chemin[..p + 1],
        _ => "",
    };
    let mut r = if dossier.is_empty() { format!("{}://{}/{}", schema, hote, c) } else { format!("{}://{}{}", schema, dossier, c) };
    // « ../ » et « ./ »
    while let Some(p) = r.find("/./") {
        r.replace_range(p..p + 2, "");
    }
    while let Some(p) = r.find("/../") {
        let debut = r[..p].rfind('/').unwrap_or(p);
        if debut < schema.len() + 3 + hote.len() {
            r.replace_range(p..p + 3, "");
        } else {
            r.replace_range(debut..p + 3, "");
        }
    }
    Some(r)
}

fn hote_de(u: &str) -> &str {
    u.split_once("://").map(|x| x.1).unwrap_or(u).split('/').next().unwrap_or("")
}

/// Dessine la liste d'ordres d'une page (décalage vertical `dy`).
fn peindre(t: &mut ros_user::dessin::Toile, r: &Rendu, dy: i32, haut: i32, bas: i32) {
    for c in &r.cmds {
        match *c {
            Cmd::Rect { x, y, w, h, c, r: ra } => {
                let y = y + dy;
                let a = c >> 24;
                if a == 0 || w <= 0 || h <= 0 || y >= bas || y + h <= haut {
                    continue;
                }
                if ra > 0 {
                    t.rect_arrondi(x, y, w, h, ra as i32, c & 0xFFFFFF, a);
                } else {
                    let (y0, y1) = (y.max(haut), (y + h).min(bas));
                    if a >= 255 {
                        t.rect(x, y0, w, y1 - y0, c & 0xFFFFFF);
                    } else {
                        t.rect_alpha(x, y0, w, y1 - y0, c & 0xFFFFFF, a);
                    }
                }
            }
            Cmd::Texte { x, y, deb, fin, c, p } => {
                let y = y + dy;
                if y < haut - 60 || y > bas + 60 {
                    continue;
                }
                let s = r.texte.get(deb as usize..fin as usize).unwrap_or("");
                t.ecrire(x, y, s, c & 0xFFFFFF, POLICES[p as usize], 100_000);
            }
            Cmd::Image { x, y, w, h, id, cx, cy, cw, ch } => {
                let y = y + dy;
                let cy = cy + dy;
                if w <= 0 || h <= 0 || y >= bas || y + h <= haut {
                    continue;
                }
                if let Some(im) = r.images.get(id as usize) {
                    t.image(x, y, w, h, &im.px, im.w as i32, im.h as i32, (cx, cy.max(haut), cx + cw, (cy + ch).min(bas)));
                }
            }
            _ => {}
        }
    }
}

struct Nav {
    f: Fenetre,
    page: &'static mut [u8],
    adresse: [u8; 512],
    adresse_n: usize,
    saisie: bool,   // focus sur la barre d'adresse
    selection: bool,
    curseur: usize, // position (octets) du curseur dans l'adresse
    ancienne: [u8; 512],
    ancienne_n: usize,
    defil: i32,
    etat: [u8; 200],
    etat_n: usize,
    /// Historique : pages précédentes et suivantes.
    precedentes: Vec<String>,
    suivantes: Vec<String>,
    /// Sécurité de la page affichée : 0 = aucune, 1 = HTTPS vérifié, 2 = HTTP en clair.
    securite: u8,
    dom: dom::Dom,
    /// Feuilles de style de l'auteur, dans l'ordre du document.
    css: Vec<String>,
    styles: Vec<style::Style>,
    images: Catalogue,
    img_noeud: Vec<Option<u16>>,
    fond_noeud: Vec<Option<u16>>,
    rendu: Rendu,
    taille_rendu: (i32, i32),
    /// Adresse réelle de la page (après redirections) : base des liens relatifs.
    url_page: String,
    /// Zone d'échange avec le moteur JS (nulle s'il est absent).
    js: *mut u8,
    /// Sites où JavaScript est autorisé (coupé partout par défaut).
    sites_js: Vec<String>,
    /// JavaScript actif sur la page affichée.
    js_actif: bool,
    /// Dernières lignes de la console JavaScript.
    console_js: String,
    /// Début du HTML renvoyé par le moteur JS (diagnostic).
    debut_html_js: String,
}

impl Nav {
    fn adresse(&self) -> &str {
        core::str::from_utf8(&self.adresse[..self.adresse_n]).unwrap_or("")
    }

    fn quitter_saisie(&mut self) {
        if self.saisie {
            self.adresse[..self.ancienne_n].copy_from_slice(&self.ancienne[..self.ancienne_n]);
            self.adresse_n = self.ancienne_n;
            self.curseur = self.adresse_n;
            self.saisie = false;
            self.selection = false;
        }
    }

    fn debut_visible(&self, largeur: i32) -> usize {
        if !self.saisie || self.selection {
            return 0;
        }
        let mut reste = largeur - 3;
        let avant = &self.adresse()[..self.curseur];
        for (i, c) in avant.char_indices().rev() {
            reste -= UI.glyphe(c).or_else(|| UI.glyphe('?')).map_or(0, |g| (g.avance + 63) / 64);
            if reste < 0 {
                return i + c.len_utf8();
            }
        }
        0
    }

    fn etat(&mut self, s: &str) {
        let mut n = s.len().min(self.etat.len());
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.etat[..n].copy_from_slice(&s.as_bytes()[..n]);
        self.etat_n = n;
    }

    fn largeur_page(&self) -> i32 {
        self.f.toile.w - DEFIL_L - 6
    }

    /// Recalcule styles et mise en page (nouvelle page ou nouvelle taille).
    fn recalculer(&mut self) {
        let w = self.largeur_page().max(100) as f32;
        let h = (self.f.toile.h - BARRE_H - 26).max(100) as f32;
        let m = css::Media { largeur: w, hauteur: h };
        let mut regles = Vec::new();
        css::analyser(UA, &m, &mut regles);
        let nb_ua = regles.len();
        for c in &self.css {
            css::analyser(c, &m, &mut regles);
        }
        let idx = css::Index::construire(&regles);
        let mut ctx = style::Ctx { vw: w, vh: h, rem: 16.0 };
        self.styles = style::cascade(&self.dom, &regles, nb_ua, &idx, &mut ctx);
        self.indexer_images();
        let images = core::mem::take(&mut self.images);
        let img_noeud = core::mem::take(&mut self.img_noeud);
        let fond_noeud = core::mem::take(&mut self.fond_noeud);
        let vis = Visuels { cat: &images, img: &img_noeud, fond: &fond_noeud };
        self.rendu = mettre_en_page_images(&self.dom, &self.styles, &ctx, w, vis);
        self.images = images;
        self.img_noeud = img_noeud;
        self.fond_noeud = fond_noeud;
        self.taille_rendu = (self.f.toile.w, self.f.toile.h);
        self.defil = self.defil.clamp(0, self.max_defil());
    }

    fn resoudre_media(&self, u: &str) -> Option<String> {
        let u = u.trim();
        if u.starts_with("data:") {
            return Some(String::from(u));
        }
        resoudre(&self.url_page, u)
    }

    fn indexer_images(&mut self) {
        let n = self.dom.n.len();
        self.img_noeud.clear();
        self.fond_noeud.clear();
        self.img_noeud.resize(n, None);
        self.fond_noeud.resize(n, None);
        for i in 0..n {
            if self.dom.n[i].balise == "img" {
                if let Some(u) = url_image(self.dom.n[i].attr("src"), self.dom.n[i].attr("srcset")) {
                    if let Some(r) = self.resoudre_media(&u) {
                        if let Some(k) = self.images.par_url.iter().position(|(x, im)| x == &r && im.is_some()) {
                            self.img_noeud[i] = Some(k as u16);
                        }
                    }
                }
            }
            if let Some(u) = self.styles.get(i).and_then(|s| s.fond_img.as_deref()) {
                if let Some(r) = self.resoudre_media(u) {
                    if let Some(k) = self.images.par_url.iter().position(|(x, im)| x == &r && im.is_some()) {
                        self.fond_noeud[i] = Some(k as u16);
                    }
                }
            }
        }
    }

    /// Télécharge le corps brut d'une ressource (image) dans `page`.
    /// Renvoie la taille, sans copie supplémentaire.
    fn telecharger_binaire(&mut self, url: &str) -> Option<usize> {
        let mut u = String::from(url);
        for _ in 0..4 {
            let pu = analyser_url(&u)?;
            let mut redir = [0u8; 512];
            let (code, taille, rn) = telecharger(&pu, self.page, &mut redir).ok()?;
            if (300..400).contains(&code) && rn > 0 {
                let r = core::str::from_utf8(&redir[..rn]).ok()?;
                u = resoudre(&u, r)?;
                continue;
            }
            if code != 200 {
                return None;
            }
            return Some(taille);
        }
        None
    }

    /// Affiche une image ouverte directement depuis la barre d'adresse.
    fn montrer_image(&mut self, url: &str, img: images::Image) {
        self.dom = if url.contains('"') {
            dom::analyser(b"<html><body><p>Image</p></body></html>")
        } else {
            let html = format!(
                "<html><body style=\"margin:8px;background:#111\"><img src=\"{}\"></body></html>",
                url
            );
            dom::analyser(html.as_bytes())
        };
        self.css.clear();
        self.images = Catalogue::vide();
        self.images.par_url.push((String::from(url), Some(Arc::new(img))));
        self.defil = 0;
        self.recalculer();
    }

    fn charger_images(&mut self) {
        self.images = Catalogue::vide();
        let mut urls: Vec<String> = Vec::new();
        let ajouter = |urls: &mut Vec<String>, u: String| {
            let bas = u.as_bytes();
            let svg = bas.len() >= 4 && bas[bas.len() - 4..].eq_ignore_ascii_case(b".svg");
            if !svg && urls.len() < MAX_IMAGES && !urls.iter().any(|x| x == &u) {
                urls.push(u);
            }
        };
        for n in &self.dom.n {
            if n.balise == "img" {
                if let Some(u) = url_image(n.attr("src"), n.attr("srcset")) {
                    if let Some(r) = self.resoudre_media(&u) {
                        ajouter(&mut urls, r);
                    }
                }
            }
        }
        for s in &self.styles {
            if let Some(u) = s.fond_img.as_deref() {
                if let Some(r) = self.resoudre_media(u) {
                    ajouter(&mut urls, r);
                }
            }
        }
        let total = urls.len();
        for (k, u) in urls.into_iter().enumerate() {
            let court = if u.len() > 72 { &u[u.len() - 72..] } else { u.as_str() };
            self.etat(&format!("image {}/{}  {}", k + 1, total, court));
            self.dessiner();
            let img = if tas_libre() < 8 << 20 {
                None
            } else if u.starts_with("data:") {
                decoder_data(&u)
            } else {
                match self.telecharger_binaire(&u) {
                    Some(n) if n <= images::MAX_OCTETS => decoder(&self.page[..n]),
                    _ => None,
                }
            };
            self.images.par_url.push((u, img.map(alloc::sync::Arc::new)));
        }
    }

    /// Page produite par le navigateur lui-même (accueil, erreurs).
    fn page_interne(&mut self, html: &str) {
        self.dom = dom::analyser(html.as_bytes());
        self.css.clear();
        self.images = Catalogue::vide();
        self.defil = 0;
        self.recalculer();
    }

    /// Télécharge une ressource texte (feuille de style), redirections suivies.
    fn telecharger_texte(&mut self, url: &str) -> Option<String> {
        let mut u = String::from(url);
        for _ in 0..4 {
            let pu = analyser_url(&u)?;
            let mut redir = [0u8; 512];
            let (code, taille, rn) = telecharger(&pu, self.page, &mut redir).ok()?;
            if (300..400).contains(&code) && rn > 0 {
                let r = core::str::from_utf8(&redir[..rn]).ok()?;
                u = resoudre(&u, r)?;
                continue;
            }
            if code != 200 {
                return None;
            }
            let mut s = String::new();
            dom::decoder(&self.page[..taille], &mut s, false);
            return Some(s);
        }
        None
    }

    /// Récupère les feuilles de style de la page (liens et <style>, @import du même site).
    fn charger_styles(&mut self) -> usize {
        self.css.clear();
        let sources = core::mem::take(&mut self.dom.feuilles);
        let base = self.url_page.clone();
        let mut nb = 0;
        for src in sources.iter() {
            match src {
                dom::Source::Interne(t) => self.css.push(t.clone()),
                dom::Source::Lien(h) => {
                    if nb >= 12 {
                        continue;
                    }
                    let Some(u) = resoudre(&base, h) else { continue };
                    self.etat("chargement des styles…");
                    self.dessiner();
                    if let Some(t) = self.telecharger_texte(&u) {
                        nb += 1;
                        // @import (même site uniquement : pas de polices Google & co.)
                        let m = css::Media { largeur: self.largeur_page() as f32, hauteur: 800.0 };
                        let mut jetables = Vec::new();
                        let imports = css::analyser(&t, &m, &mut jetables);
                        for i in imports {
                            let Some(ui) = resoudre(&u, &i) else { continue };
                            if hote_de(&ui) == hote_de(&u) && nb < 12 {
                                if let Some(ti) = self.telecharger_texte(&ui) {
                                    nb += 1;
                                    self.css.push(ti);
                                }
                            }
                        }
                        self.css.push(t);
                    }
                }
            }
        }
        self.dom.feuilles = sources;
        nb
    }

    fn js_autorise(&self) -> bool {
        let h = hote_de(&self.url_page);
        !h.is_empty() && self.sites_js.iter().any(|x| x == h)
    }

    /// Échange avec le moteur JS : requête (genre, cible, données) → (HTML, console, drapeaux).
    fn echange_js(&mut self, genre: u32, cible: u32, donnees: &[u8]) -> Option<(String, String, u32)> {
        if self.js.is_null() {
            return None;
        }
        let z = self.js;
        let mot = |i: usize| unsafe { (z as *const u32).add(i).read_volatile() };
        let ecrire = |i: usize, v: u32| unsafe { (z as *mut u32).add(i).write_volatile(v) };
        let n = donnees.len().min((4 << 20) - 4096);
        unsafe { core::ptr::copy_nonoverlapping(donnees.as_ptr(), z.add(4096), n) };
        ecrire(1, genre);
        ecrire(2, cible);
        ecrire(3, n as u32);
        ecrire(5, self.largeur_page() as u32);
        ecrire(6, (self.f.toile.h - BARRE_H - 26) as u32);
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        ecrire(0, 1);
        // le moteur a 20 s au plus (boucles infinies coupées par Boa)
        let mut attente = 0;
        while mot(0) != 2 {
            sys::sleep_ms(3);
            attente += 3;
            if attente > 20_000 {
                ecrire(0, 0);
                return None;
            }
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let total = (mot(4) as usize).min((4 << 20) - 16);
        let drapeaux = mot(7);
        let rep = unsafe { core::slice::from_raw_parts(z.add(4 << 20), total) };
        let (mut html, mut log) = (String::new(), String::new());
        let mut i = 0;
        while i + 5 <= rep.len() {
            let t = rep[i];
            let l = (u32::from_le_bytes([rep[i + 1], rep[i + 2], rep[i + 3], rep[i + 4]]) as usize).min(rep.len() - i - 5);
            let d = String::from_utf8_lossy(&rep[i + 5..i + 5 + l]).into_owned();
            match t {
                b'H' => html = d,
                b'L' => log = d,
                _ => {}
            }
            i += 5 + l;
        }
        ecrire(0, 0);
        Some((html, log, drapeaux))
    }

    /// Exécute les scripts de la page dans le moteur isolé ; renvoie un résumé.
    fn executer_js(&mut self, source: &[u8], url: &str) -> String {
        let scripts = core::mem::take(&mut self.dom.scripts);
        let mut charge = Vec::new();
        fn rec(v: &mut Vec<u8>, t: u8, d: &[u8]) {
            v.push(t);
            v.extend_from_slice(&(d.len() as u32).to_le_bytes());
            v.extend_from_slice(d);
        }
        rec(&mut charge, b'U', url.as_bytes());
        rec(&mut charge, b'H', source);
        let total = scripts.len();
        let mut nb = 0;
        for (k, s) in scripts.iter().enumerate() {
            if charge.len() > (4 << 20) - 200_000 || k >= 60 {
                break;
            }
            match s {
                dom::Source::Interne(t) => {
                    rec(&mut charge, b'N', format!("script {} (dans la page)", k + 1).as_bytes());
                    rec(&mut charge, b'S', t.as_bytes());
                    nb += 1;
                }
                dom::Source::Lien(h) => {
                    let Some(u) = resoudre(url, h) else { continue };
                    self.etat(&format!("chargement des scripts… ({}/{})", k + 1, total));
                    self.dessiner();
                    if let Some(t) = self.telecharger_texte(&u) {
                        if charge.len() + t.len() > (4 << 20) - 100_000 {
                            continue;
                        }
                        rec(&mut charge, b'N', u.as_bytes());
                        rec(&mut charge, b'S', t.as_bytes());
                        nb += 1;
                    }
                }
            }
        }
        self.etat(&format!("JavaScript ({} scripts, programme isolé)…", nb));
        self.dessiner();
        match self.echange_js(1, 0, &charge) {
            Some((html, log, _)) if !html.is_empty() => {
                self.debut_html_js = html.chars().take(400).collect();
                self.dom = dom::analyser(html.as_bytes());
                self.js_actif = true;
                let erreurs = log.lines().filter(|l| l.starts_with("[erreur]")).count();
                self.console_js = log;
                if erreurs > 0 {
                    format!("JS isolé : {} scripts, {} erreur{}", nb, erreurs, if erreurs > 1 { "s" } else { "" })
                } else {
                    format!("JS isolé : {} scripts", nb)
                }
            }
            _ => String::from("JS : pas de réponse du moteur"),
        }
    }

    /// Clic sur un élément écouté par JavaScript ; renvoie vrai si l'action par défaut est empêchée.
    fn evenement_js(&mut self, k: u32) -> bool {
        match self.echange_js(2, k, &[]) {
            Some((html, log, d)) => {
                if !html.is_empty() {
                    self.dom = dom::analyser(html.as_bytes());
                    self.recalculer();
                }
                if let Some(l) = log.lines().rev().find(|l| !l.trim().is_empty()) {
                    let l = String::from(l);
                    self.etat(&format!("console : {}", l));
                }
                d & 1 != 0
            }
            None => false,
        }
    }

    fn charger(&mut self) {
        if self.adresse_n == 0 {
            self.url_page.clear();
            self.securite = 0;
            self.js_actif = false;
            self.console_js.clear();
            self.debut_html_js.clear();
            self.page_interne(ACCUEIL);
            self.etat("Cliquez dans la barre pour saisir une adresse ou lancer une recherche.");
            return;
        }
        let mut url = String::from(self.adresse());
        if !url.contains("://") {
            url = format!("https://{}", url);
        }
        for _ in 0..6 {
            let Some(u) = analyser_url(&url) else {
                self.etat("adresse invalide");
                return;
            };
            let https = u.https;
            self.etat("chargement…");
            self.dessiner();
            let mut redir = [0u8; 512];
            match telecharger(&u, self.page, &mut redir) {
                Ok((code, _, rn)) if (300..400).contains(&code) && rn > 0 => {
                    let r = String::from(core::str::from_utf8(&redir[..rn]).unwrap_or(""));
                    match resoudre(&url, &r) {
                        Some(n) => url = n,
                        None => break,
                    }
                    self.remplacer_adresse(&url.clone());
                }
                Ok((code, taille, _)) => {
                    self.securite = if https { 1 } else { 2 };
                    self.url_page = url.clone();
                    self.remplacer_adresse(&url);
                    if est_image(&self.page[..taille]) {
                        self.etat("décodage de l'image…");
                        self.dessiner();
                        if let Some(img) = decoder(&self.page[..taille.min(images::MAX_OCTETS)]) {
                            let (iw, ih) = (img.w, img.h);
                            self.montrer_image(&url, img);
                            let secu = if https { "HTTPS, certificat vérifié" } else { "HTTP non chiffré" };
                            self.etat(&format!("{} — image {}×{} — {} Kio", secu, iw, ih, taille / 1024));
                            return;
                        }
                    }
                    let html = self.page[..taille].iter().take(2048).any(|&b| b == b'<');
                    self.js_actif = false;
                    let source_js = if html && self.js_autorise() && !self.js.is_null() { Some(self.page[..taille].to_vec()) } else { None };
                    self.etat("analyse HTML…");
                    self.dessiner();
                    self.dom = if html {
                        dom::analyser(&self.page[..taille])
                    } else {
                        // texte brut : affiché tel quel
                        let mut t = String::from("<html><body><pre>");
                        let mut s = String::new();
                        dom::decoder(&self.page[..taille], &mut s, false);
                        t.push_str(&s.replace('&', "&amp;").replace('<', "&lt;"));
                        t.push_str("</pre></body></html>");
                        dom::analyser(t.as_bytes())
                    };
                    self.etat("chargement CSS…");
                    self.dessiner();
                    let nb = self.charger_styles();
                    let info_js = match source_js {
                        Some(src) => self.executer_js(&src, &url),
                        None => String::from(if self.js_autorise() { "JS indisponible" } else { "sans JavaScript" }),
                    };
                    self.etat("mise en page…");
                    self.dessiner();
                    self.recalculer();
                    self.charger_images();
                    self.etat("mise en page finale…");
                    self.dessiner();
                    self.defil = 0;
                    // Recalcul après images : seulement si au moins une image a été décodée.
                    if self.images.par_url.iter().any(|(_, i)| i.is_some()) {
                        self.recalculer();
                    }
                    let secu = if https { "HTTPS, certificat vérifié" } else { "HTTP non chiffré" };
                    let e = format!(
                        "{} — code {} — {} Kio — {} feuille{} CSS — {} liens — sans cookie — {}",
                        secu,
                        code,
                        taille / 1024,
                        nb,
                        if nb > 1 { "s" } else { "" },
                        self.rendu.liens.len(),
                        info_js
                    );
                    self.etat(&e);
                    return;
                }
                Err(e) => {
                    self.securite = 0;
                    let html = format!(
                        "<html><body style=\"font-family:sans-serif;margin:0;background:#f5f5f7;color:#1d1d1f\"><div style=\"max-width:560px;margin:80px auto;padding:32px;background:#fff;border-radius:14px;border:1px solid #e5e5ea\"><h1 style=\"margin-top:0\">Page indisponible</h1><p>{}</p><p style=\"color:#86868b\">{}</p></div></body></html>",
                        e,
                        url.replace('<', "&lt;")
                    );
                    self.page_interne(&html);
                    self.etat(e);
                    return;
                }
            }
        }
        self.etat("trop de redirections");
    }

    fn memoriser(&mut self, ancienne: String) {
        if self.precedentes.last() != Some(&ancienne) {
            self.precedentes.push(ancienne);
            if self.precedentes.len() > 50 {
                self.precedentes.remove(0);
            }
        }
        self.suivantes.clear();
    }

    fn remplacer_adresse(&mut self, s: &str) {
        let mut n = s.len().min(self.adresse.len());
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.adresse[..n].copy_from_slice(&s.as_bytes()[..n]);
        self.adresse_n = n;
    }

    fn precedent(&mut self) {
        if let Some(a) = self.precedentes.pop() {
            self.suivantes.push(String::from(self.adresse()));
            self.remplacer_adresse(&a);
            self.charger();
        }
    }

    fn suivant(&mut self) {
        if let Some(a) = self.suivantes.pop() {
            self.precedentes.push(String::from(self.adresse()));
            self.remplacer_adresse(&a);
            self.charger();
        }
    }

    fn max_defil(&self) -> i32 {
        (self.rendu.hauteur - (self.f.toile.h - BARRE_H - 26)).max(0)
    }

    fn defiler(&mut self, d: i32) {
        self.defil = (self.defil + d).clamp(0, self.max_defil());
    }

    fn suivre(&mut self, k: u32) {
        let Some(h) = self.rendu.liens.get(k as usize - 1).cloned() else { return };
        let base = if self.url_page.is_empty() { String::from(self.adresse()) } else { self.url_page.clone() };
        let Some(cible) = resoudre(&base, &h) else { return };
        let ancienne = String::from(self.adresse());
        self.memoriser(ancienne);
        self.remplacer_adresse(&cible);
        self.charger();
    }

    fn dessiner(&mut self) {
        let (lw, lh) = (self.f.toile.w, self.f.toile.h);
        let autorise = self.js_autorise();
        let xa = CHAMP_X + 14 + match self.securite { 1 => 20, 2 => 22, _ => 0 };
        let largeur_adresse = lw - xa - 36 - JS_L;
        let debut = self.debut_visible(largeur_adresse);
        let t = &mut self.f.toile;
        // Page
        t.rect(0, BARRE_H, lw, lh - BARRE_H, self.rendu.fond & 0xFFFFFF);
        peindre(t, &self.rendu, BARRE_H - self.defil, BARRE_H, lh - 26);
        // Barre de défilement
        let vue = lh - BARRE_H - 26;
        let hd = self.rendu.hauteur;
        if hd > vue {
            let (bx, by) = (lw - DEFIL_L - 4, BARRE_H + 4);
            let piste = vue - 8;
            let pouce = (piste * vue / hd.max(1)).max(30);
            let md = (hd - vue).max(1);
            let pos = (piste - pouce) * self.defil / md;
            t.rect_arrondi(bx, by, DEFIL_L - 2, piste, 5, 0x808080, 50);
            t.rect_arrondi(bx, by + pos, DEFIL_L - 2, pouce, 5, 0x636366, 230);
        }
        // Barre d'outils (dessinée par-dessus le contenu)
        t.rect(0, 0, lw, BARRE_H, BARRE);
        t.rect_alpha(0, BARRE_H - 1, lw, 1, 0x000000, 120);
        let actif = |ok: bool| if ok { TEXTE } else { 0x636366 };
        t.ecrire(18, 33, "←", actif(!self.precedentes.is_empty()), &TITRE, 30);
        t.ecrire(54, 33, "→", actif(!self.suivantes.is_empty()), &TITRE, 30);
        recharger(t, 104, 26, TEXTE);
        t.rect_arrondi(CHAMP_X, 10, lw - CHAMP_X - 24 - JS_L, 32, 9, if self.selection { 0x28516A } else { CHAMP }, 255);
        // bouton « JS » : autorisation de JavaScript pour ce site
        {
            let bx = lw - 16 - JS_L;
            t.rect_arrondi(bx, 10, JS_L, 32, 9, if autorise { 0x1F5F33 } else { CHAMP }, 255);
            let c = if autorise { ACCENT } else { 0x8E8E93 };
            let lt = UI_GRAS.largeur("JS");
            t.ecrire(bx + (JS_L - lt) / 2, 31, "JS", c, &UI_GRAS, JS_L);
        }
        match self.securite {
            1 => cadenas(t, CHAMP_X + 14, 16, ACCENT),
            2 => avertissement(t, CHAMP_X + 14, 17, 0xFF9F0A),
            _ => {}
        }
        let a = core::str::from_utf8(&self.adresse[..self.adresse_n]).unwrap_or("");
        if largeur_adresse > 0 {
            let texte = if a.is_empty() { "Adresse ou recherche" } else { &a[debut..] };
            t.ecrire(xa, 31, texte, if self.saisie { TEXTE } else { DOUX }, &UI, largeur_adresse);
            if self.saisie && !self.selection {
                let wc = UI.largeur(&a[debut..self.curseur]);
                t.rect(xa + wc.min(largeur_adresse - 1), 16, 2, 20, ACCENT);
            }
        }
        // État en bas
        let e = core::str::from_utf8(&self.etat[..self.etat_n]).unwrap_or("");
        t.rect(0, lh - 26, lw, 26, FOND);
        t.rect_alpha(0, lh - 26, lw, 1, 0xFFFFFF, 20);
        t.ecrire(16, lh - 8, e, DOUX, &PETIT, lw - 32);
        self.f.presenter();
    }

    fn touche(&mut self, c: char) -> bool {
        let page = self.f.toile.h - BARRE_H - 80;
        if !self.saisie {
            match c {
                HAUT => self.defiler(-60),
                BAS => self.defiler(60),
                PAGE_HAUT => self.defiler(-page),
                PAGE_BAS | ' ' => self.defiler(page),
                '\x08' => self.precedent(),
                '`' => {
                    // console JavaScript (diagnostic)
                    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;");
                    let html = format!(
                        "<html><body style=\"margin:0;background:#1c1c1e;color:#f2f2f7\"><div style=\"padding:20px\"><h2>Console JavaScript</h2><p style=\"color:#8e8e93\">{} — JS {}</p><pre>{}</pre><h3>Début du HTML renvoyé</h3><pre style=\"white-space:pre-wrap\">{}</pre></div></body></html>",
                        esc(&self.url_page),
                        if self.js_actif { "actif" } else { "inactif" },
                        esc(&self.console_js),
                        esc(&self.debut_html_js)
                    );
                    self.page_interne(&html);
                }
                _ => return false,
            }
            return true;
        }
        const GAUCHE: char = '\u{E005}';
        const DROITE: char = '\u{E006}';
        match c {
            HAUT | PAGE_HAUT | BAS | PAGE_BAS => {}
            GAUCHE => {
                if self.selection {
                    self.selection = false;
                    self.curseur = 0;
                    return true;
                }
                while self.curseur > 0 {
                    self.curseur -= 1;
                    if self.adresse[self.curseur] & 0xC0 != 0x80 {
                        break;
                    }
                }
            }
            DROITE => {
                if self.selection {
                    self.selection = false;
                    self.curseur = self.adresse_n;
                    return true;
                }
                while self.curseur < self.adresse_n {
                    self.curseur += 1;
                    if self.curseur == self.adresse_n || self.adresse[self.curseur] & 0xC0 != 0x80 {
                        break;
                    }
                }
            }
            '\n' => {
                let url = adresse::destination(self.adresse(), self.adresse.len());
                let vide = self.adresse().trim().is_empty();
                self.quitter_saisie();
                if let Some(url) = url {
                    if self.adresse() != url {
                        self.memoriser(String::from(self.adresse()));
                    }
                    self.remplacer_adresse(&url);
                    self.charger();
                } else if !vide {
                    self.etat("Adresse invalide ou recherche trop longue.");
                }
            }
            '\x1b' => self.quitter_saisie(),
            '\x08' => {
                if self.selection {
                    self.effacer_selection();
                } else if self.curseur > 0 {
                    let mut d = self.curseur - 1;
                    while d > 0 && self.adresse[d] & 0xC0 == 0x80 {
                        d -= 1;
                    }
                    self.adresse.copy_within(self.curseur..self.adresse_n, d);
                    self.adresse_n -= self.curseur - d;
                    self.curseur = d;
                }
            }
            c if !c.is_control() && !('\u{E000}'..='\u{F8FF}').contains(&c) => {
                self.effacer_selection();
                let mut b = [0u8; 4];
                let s = c.encode_utf8(&mut b);
                let l = s.len();
                if self.adresse_n + l < self.adresse.len() {
                    self.adresse.copy_within(self.curseur..self.adresse_n, self.curseur + l);
                    self.adresse[self.curseur..self.curseur + l].copy_from_slice(s.as_bytes());
                    self.adresse_n += l;
                    self.curseur += l;
                }
            }
            _ => return false,
        }
        true
    }

    fn effacer_selection(&mut self) {
        if self.selection {
            self.adresse_n = 0;
            self.curseur = 0;
            self.selection = false;
        }
    }

    fn clic(&mut self, x: i32, y: i32) {
        if y < BARRE_H {
            if x < 44 {
                self.quitter_saisie();
                self.precedent();
            } else if x < 80 {
                self.quitter_saisie();
                self.suivant();
            } else if x < CHAMP_X {
                self.quitter_saisie();
                self.charger(); // actualiser
            } else if x >= self.f.toile.w - 16 - JS_L {
                // bouton JS : autoriser / interdire JavaScript sur ce site, puis recharger
                self.quitter_saisie();
                let h = String::from(hote_de(&self.url_page));
                if !h.is_empty() {
                    if let Some(i) = self.sites_js.iter().position(|x| *x == h) {
                        self.sites_js.remove(i);
                    } else {
                        self.sites_js.push(h);
                    }
                    self.charger();
                }
            } else {
                if !self.saisie {
                    self.ancienne[..self.adresse_n].copy_from_slice(&self.adresse[..self.adresse_n]);
                    self.ancienne_n = self.adresse_n;
                    self.saisie = true;
                    self.selection = true;
                    self.curseur = self.adresse_n;
                    return;
                }
                let debut = CHAMP_X + 14 + if self.securite == 1 { 20 } else if self.securite == 2 { 22 } else { 0 };
                let visible = self.debut_visible(self.f.toile.w - debut - 36 - JS_L);
                let a = &self.adresse()[visible..];
                let pos = a.char_indices().find(|&(i, _)| debut + UI.largeur(&a[..i]) + 4 > x);
                self.curseur = pos.map_or(self.adresse_n, |(i, _)| visible + i);
                self.selection = false;
            }
            return;
        }
        self.quitter_saisie();
        let lw = self.f.toile.w;
        if x >= lw - DEFIL_L - 6 {
            let vue = self.f.toile.h - BARRE_H - 26;
            let pos = BARRE_H + 4 + if self.max_defil() > 0 { (vue - 8) * self.defil / self.max_defil() } else { 0 };
            self.defiler(if y < pos { -(vue - 60) } else { vue - 60 });
            return;
        }
        // coordonnées dans le document
        let (dx, dy) = (x, y - BARRE_H + self.defil);
        let mut lien = 0;
        let mut js = None;
        for c in &self.rendu.cmds {
            if let Cmd::Zone { x, y, w, h, lien: l } = *c {
                if dx >= x && dx < x + w && dy >= y && dy < y + h {
                    if l & 0x8000_0000 != 0 {
                        if js.is_none() {
                            js = Some(l & 0x7FFF_FFFF);
                        }
                    } else if lien == 0 {
                        lien = l;
                    }
                    if js.is_some() && lien != 0 {
                        break;
                    }
                }
            }
        }
        if let Some(k) = js {
            if self.js_actif {
                // lien porté par l'élément écouté lui-même
                let href = self.dom.n.iter().find(|n| n.attr("data-ros-js").and_then(|v| v.parse::<u32>().ok()) == Some(k)).and_then(|n| n.attr("href").map(String::from));
                let empeche = self.evenement_js(k);
                if !empeche {
                    if let Some(h) = href.filter(|h| !h.starts_with('#') && !h.starts_with("javascript:")) {
                        let base = self.url_page.clone();
                        if let Some(cible) = resoudre(&base, &h) {
                            let ancienne = String::from(self.adresse());
                            self.memoriser(ancienne);
                            self.remplacer_adresse(&cible);
                            self.charger();
                            return;
                        }
                    }
                    if lien != 0 {
                        self.suivre(lien);
                    }
                }
                return;
            }
        }
        if lien != 0 {
            self.suivre(lien);
        }
    }
}

/// Cadenas (14×18) : anse + corps arrondi.
fn cadenas(t: &mut ros_user::dessin::Toile, x: i32, y: i32, c: u32) {
    t.rect_arrondi(x + 2, y, 10, 12, 5, c, 255);
    t.rect_arrondi(x + 4, y + 2, 6, 10, 3, CHAMP, 255);
    t.rect_arrondi(x, y + 8, 14, 11, 3, c, 255);
    t.rect(x + 6, y + 12, 2, 4, CHAMP);
}

/// Triangle d'avertissement (page non chiffrée).
fn avertissement(t: &mut ros_user::dessin::Toile, x: i32, y: i32, c: u32) {
    for k in 0..16 {
        let demi = k * 9 / 16;
        t.rect(x + 9 - demi, y + k, 2 * demi + 1, 1, c);
    }
    t.rect(x + 8, y + 5, 2, 6, 0x1C1C1E);
    t.rect(x + 8, y + 12, 2, 2, 0x1C1C1E);
}

/// Flèche circulaire « actualiser » (cercle ouvert + pointe).
fn recharger(t: &mut ros_user::dessin::Toile, cx: i32, cy: i32, c: u32) {
    // cercle de rayon 8, ouvert en haut à droite (points par octants)
    const P: [(i32, i32); 28] = [
        (0, -8), (-3, -7), (-5, -6), (-7, -4), (-8, -1), (-8, 2), (-7, 4), (-5, 6), (-3, 7), (0, 8), (3, 7), (5, 6),
        (7, 4), (8, 1), (8, -2), (-2, -8), (-4, -7), (-6, -5), (-8, -3), (-8, 0), (-8, 3), (-6, 5), (-4, 7), (-1, 8),
        (2, 8), (4, 7), (6, 5), (8, 3),
    ];
    for &(dx, dy) in P.iter() {
        t.rect(cx + dx, cy + dy, 2, 2, c);
    }
    // pointe de flèche en haut à droite
    for k in 0..5 {
        t.rect(cx + 3 + k, cy - 9 + k, 2, 2, c);
        t.rect(cx + 7, cy - 9 + k, 2, 2, c);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let Some(tas) = sys::mem_alloc(TAILLE_TAS) else { sys::exit(3) };
    unsafe { TAS.lock().init(tas, TAILLE_TAS) };
    let Some(f) = Fenetre::ouvrir(ZONE, "Navigateur", L_INIT as u32, H_INIT as u32) else { sys::exit(1) };
    let Some(p) = sys::mem_alloc(PAGE_MAX) else { sys::exit(2) };
    let mut nav = Nav {
        f,
        page: unsafe { core::slice::from_raw_parts_mut(p, PAGE_MAX) },
        adresse: [0; 512],
        adresse_n: 0,
        saisie: false,
        selection: false,
        curseur: 0,
        ancienne: [0; 512],
        ancienne_n: 0,
        defil: 0,
        etat: [0; 200],
        etat_n: 0,
        precedentes: Vec::new(),
        suivantes: Vec::new(),
        securite: 0,
        dom: dom::analyser(b""),
        css: Vec::new(),
        styles: Vec::new(),
        images: Catalogue::vide(),
        img_noeud: Vec::new(),
        fond_noeud: Vec::new(),
        rendu: Rendu::vide(),
        taille_rendu: (0, 0),
        url_page: String::new(),
        js: ros_user::fenetre::projeter(ZONE_JS).map(|(b, _)| b).unwrap_or(core::ptr::null_mut()),
        sites_js: Vec::new(),
        js_actif: false,
        console_js: String::new(),
        debut_html_js: String::new(),
    };
    nav.charger();
    nav.dessiner();
    loop {
        let mut change = false;
        while let Some(e) = nav.f.evenement() {
            match e.kind {
                EV_FERMER => sys::exit(0),
                EV_TAILLE => change |= nav.f.redimensionner(e.dx, e.dy),
                EV_KEY => {
                    if let Some(c) = char::from_u32(e.a) {
                        change |= nav.touche(c);
                    }
                }
                EV_CLIC => {
                    nav.clic(e.dx, e.dy);
                    change = true;
                }
                EV_MOLETTE => {
                    nav.defiler(e.dy.clamp(-3, 3) * 25);
                    change = true;
                }
                _ => {}
            }
        }
        if nav.taille_rendu != (nav.f.toile.w, nav.f.toile.h) {
            nav.recalculer();
            change = true;
        }
        if change {
            nav.dessiner();
        }
        sys::sleep_ms(10);
    }
}

const ACCUEIL: &str = "<html><body style=\"margin:0;font-family:sans-serif;background:#f5f5f7;color:#1d1d1f\"><div style=\"max-width:620px;margin:70px auto;padding:0 24px\"><h1>Navigateur R OS</h1><p>Sans cookie, sans JavaScript, sans pistage. HTTPS avec certificats vérifiés : un certificat invalide bloque la page.</p><p style=\"color:#6e6e73\">Moteur maison : HTML, CSS, images PNG JPEG GIF BMP, flex, grille, tableaux.</p></div></body></html>";

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    sys::exit(101)
}
