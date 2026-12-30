//! Serveur SSH 2 minimal (RFC 4253/4252/4254), sans allocation.
//!
//! Algorithmes (un seul de chaque, les plus sûrs et les plus simples) :
//!   échange de clés  curve25519-sha256 (+ « kex-strict », parade à Terrapin)
//!   clé d'hôte       ssh-ed25519
//!   chiffrement      chacha20-poly1305@openssh.com (chiffrement authentifié)
//!   authentification clé publique ssh-ed25519 uniquement (pas de mot de passe)
//! Canal : une session, « shell » interactif ou « exec ».
//!
//! Le module est indépendant du système : il parle à un `Io` (flux d'octets)
//! et à un `Shell` (exécution des commandes), ce qui permet de le tester sous
//! Linux contre le client OpenSSH avant de le lancer sur R OS.

use crate::cmd::Action;
use chacha20::cipher::{KeyIvInit, StreamCipher, StreamCipherSeek};
use chacha20::ChaCha20Legacy;
use core::fmt::Write;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use poly1305::universal_hash::KeyInit;
use poly1305::Poly1305;
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

pub const VERSION: &[u8] = b"SSH-2.0-ROS_0.1";
const MAX_PAQUET: usize = 35_000;

pub trait Io {
    /// Lit des octets (0 = connexion fermée).
    fn recv(&mut self, buf: &mut [u8]) -> usize;
    fn send(&mut self, data: &[u8]) -> bool;
    /// Comme `recv`, mais `None` si rien n'arrive en `ms` millisecondes.
    fn recv_delai(&mut self, buf: &mut [u8], _ms: u32) -> Option<usize> {
        Some(self.recv(buf))
    }
}

pub trait Shell {
    /// Exécute une commande, écrit sa sortie, renvoie l'action à mener.
    fn exec(&mut self, ligne: &str, out: &mut dyn Write) -> Action;
    /// Journal (connexions, refus) : affiché sur l'écran du système.
    fn journal(&mut self, msg: &str);
    /// Bureau à distance (canal « direct-tcpip » vers localhost:5900).
    fn vnc_ouvrir(&mut self) -> bool {
        false
    }
    fn vnc_recevoir(&mut self, _d: &[u8]) {}
    /// Prochains octets à envoyer au client VNC (au plus `out.len()`).
    fn vnc_sortie(&mut self, _out: &mut [u8]) -> usize {
        0
    }
    fn vnc_fermer(&mut self) {}
}

/// Canal VNC ouvert : numéro du client, fenêtre d'envoi restante, paquet maximal.
struct CanalVnc {
    pair: u32,
    fenetre: u32,
    paquet_max: u32,
    recu: u32,
}

pub struct Config<'a> {
    pub graine_hote: [u8; 32],
    pub cles_autorisees: &'a [[u8; 32]],
    pub alea: fn() -> u64,
}

/// Tampons de travail (≈ 140 Kio), fournis par l'appelant.
pub struct Tampons {
    pub lu: [u8; MAX_PAQUET + 64],
    pub lu_n: usize,
    pub paquet: [u8; MAX_PAQUET + 64],
    pub sortie: [u8; MAX_PAQUET + 64],
    pub envoi: [u8; MAX_PAQUET + 64],
    pub texte: [u8; 8192],
    pub i_c: [u8; 2048],
    pub i_c_n: usize,
    pub i_s: [u8; 1024],
    pub i_s_n: usize,
}

// ---------------------------------------------------------------------------
// Encodage
// ---------------------------------------------------------------------------

struct W<'a> {
    b: &'a mut [u8],
    n: usize,
}
impl W<'_> {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.b[self.n] = v;
        self.n += 1;
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.b[self.n..self.n + 4].copy_from_slice(&v.to_be_bytes());
        self.n += 4;
        self
    }
    fn raw(&mut self, d: &[u8]) -> &mut Self {
        self.b[self.n..self.n + d.len()].copy_from_slice(d);
        self.n += d.len();
        self
    }
    fn s(&mut self, d: &[u8]) -> &mut Self {
        self.u32(d.len() as u32).raw(d)
    }
    fn mpint(&mut self, d: &[u8]) -> &mut Self {
        let mut i = 0;
        while i < d.len() && d[i] == 0 {
            i += 1;
        }
        let d = &d[i..];
        if !d.is_empty() && d[0] & 0x80 != 0 {
            self.u32(d.len() as u32 + 1).u8(0).raw(d)
        } else {
            self.s(d)
        }
    }
}

struct R<'a> {
    b: &'a [u8],
    i: usize,
}
impl<'a> R<'a> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.i)?;
        self.i += 1;
        Some(v)
    }
    fn u32(&mut self) -> Option<u32> {
        let v = u32::from_be_bytes(self.b.get(self.i..self.i + 4)?.try_into().ok()?);
        self.i += 4;
        Some(v)
    }
    fn s(&mut self) -> Option<&'a [u8]> {
        let n = self.u32()? as usize;
        let v = self.b.get(self.i..self.i + n)?;
        self.i += n;
        Some(v)
    }
    fn bool(&mut self) -> Option<bool> {
        Some(self.u8()? != 0)
    }
}

fn liste_contient(liste: &[u8], nom: &str) -> bool {
    liste.split(|&c| c == b',').any(|x| x == nom.as_bytes())
}

/// Blob de clé publique ed25519 → 32 octets.
fn cle_ed25519(blob: &[u8]) -> Option<[u8; 32]> {
    let mut r = R { b: blob, i: 0 };
    if r.s()? != b"ssh-ed25519" {
        return None;
    }
    r.s()?.try_into().ok()
}

/// Décode une ligne « ssh-ed25519 AAAA… commentaire » d'authorized_keys.
pub fn lire_authorized_key(ligne: &str) -> Option<[u8; 32]> {
    let mut it = ligne.split_whitespace();
    if it.next()? != "ssh-ed25519" {
        return None;
    }
    let b64 = it.next()?.as_bytes();
    let mut out = [0u8; 64];
    let mut n = 0;
    let mut acc = 0u32;
    let mut bits = 0;
    for &c in b64 {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            if n >= out.len() {
                return None;
            }
            out[n] = (acc >> bits) as u8;
            n += 1;
        }
    }
    cle_ed25519(&out[..n])
}

// ---------------------------------------------------------------------------
// Chiffrement chacha20-poly1305@openssh.com
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Sens {
    actif: bool,
    k_long: [u8; 32],  // K_1 : chiffre la longueur
    k_corps: [u8; 32], // K_2 : chiffre le contenu, dérive la clé Poly1305
    seq: u32,
}

impl Sens {
    fn nouveau() -> Self {
        Self { actif: false, k_long: [0; 32], k_corps: [0; 32], seq: 0 }
    }
    fn nonce(&self) -> [u8; 8] {
        (self.seq as u64).to_be_bytes()
    }
    fn cle_poly(&self) -> [u8; 32] {
        let mut bloc = [0u8; 64];
        ChaCha20Legacy::new(&self.k_corps.into(), &self.nonce().into()).apply_keystream(&mut bloc);
        bloc[..32].try_into().unwrap()
    }
}

// ---------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------

struct Session<'a, I: Io> {
    io: &'a mut I,
    t: &'a mut Tampons,
    tx: Sens,
    rx: Sens,
}

impl<I: Io> Session<'_, I> {
    fn lire_exact(&mut self, n: usize) -> Result<(), &'static str> {
        while self.t.lu_n < n {
            let k = self.io.recv(&mut self.t.lu[self.t.lu_n..]);
            if k == 0 {
                return Err("connexion fermée");
            }
            self.t.lu_n += k;
        }
        Ok(())
    }

    fn consommer(&mut self, n: usize) {
        self.t.lu.copy_within(n..self.t.lu_n, 0);
        self.t.lu_n -= n;
    }

    /// Reçoit un paquet : son contenu est copié dans `t.paquet`, renvoie sa taille.
    fn recevoir(&mut self) -> Result<usize, &'static str> {
        self.lire_exact(4)?;
        let mut tete: [u8; 4] = self.t.lu[..4].try_into().unwrap();
        if self.rx.actif {
            ChaCha20Legacy::new(&self.rx.k_long.into(), &self.rx.nonce().into()).apply_keystream(&mut tete);
        }
        let long = u32::from_be_bytes(tete) as usize;
        if !(5..=MAX_PAQUET).contains(&long) {
            return Err("taille de paquet invalide");
        }
        let mac = if self.rx.actif { 16 } else { 0 };
        self.lire_exact(4 + long + mac)?;
        if self.rx.actif {
            let attendu = Poly1305::new(&self.rx.cle_poly().into()).compute_unpadded(&self.t.lu[..4 + long]);
            if !crate::crypto::eq_ct(&attendu, &self.t.lu[4 + long..4 + long + 16]) {
                return Err("authentification du paquet échouée");
            }
            let mut c = ChaCha20Legacy::new(&self.rx.k_corps.into(), &self.rx.nonce().into());
            c.seek(64u64);
            c.apply_keystream(&mut self.t.lu[4..4 + long]);
        }
        let pad = self.t.lu[4] as usize;
        if pad + 1 > long {
            return Err("bourrage invalide");
        }
        let n = long - 1 - pad;
        self.t.paquet[..n].copy_from_slice(&self.t.lu[5..5 + n]);
        self.consommer(4 + long + mac);
        self.rx.seq = self.rx.seq.wrapping_add(1);
        Ok(n)
    }

    /// Envoie un paquet dont le contenu est `t.sortie[..n]`.
    fn envoyer(&mut self, n: usize) -> Result<(), &'static str> {
        let aligne = if self.tx.actif { 1 + n } else { 5 + n };
        let mut pad = 8 - aligne % 8;
        if pad < 4 {
            pad += 8;
        }
        let long = 1 + n + pad;
        let p = &mut self.t.envoi;
        p[..4].copy_from_slice(&(long as u32).to_be_bytes());
        p[4] = pad as u8;
        p[5..5 + n].copy_from_slice(&self.t.sortie[..n]);
        for k in 0..pad {
            p[5 + n + k] = (k as u8).wrapping_mul(31);
        }
        let mut total = 4 + long;
        if self.tx.actif {
            ChaCha20Legacy::new(&self.tx.k_long.into(), &self.tx.nonce().into()).apply_keystream(&mut p[..4]);
            let mut c = ChaCha20Legacy::new(&self.tx.k_corps.into(), &self.tx.nonce().into());
            c.seek(64u64);
            c.apply_keystream(&mut p[4..total]);
            let tag = Poly1305::new(&self.tx.cle_poly().into()).compute_unpadded(&p[..total]);
            p[total..total + 16].copy_from_slice(&tag);
            total += 16;
        }
        self.tx.seq = self.tx.seq.wrapping_add(1);
        if self.io.send(&self.t.envoi[..total]) { Ok(()) } else { Err("envoi impossible") }
    }

    /// Construit puis envoie un paquet.
    fn paquet(&mut self, f: impl FnOnce(&mut W)) -> Result<(), &'static str> {
        let n = {
            let mut w = W { b: &mut self.t.sortie, n: 0 };
            f(&mut w);
            w.n
        };
        self.envoyer(n)
    }

    /// Envoie du texte sur le canal, découpé en paquets (et \n → \r\n si pty).
    fn donnees(&mut self, canal: u32, texte: &[u8], pty: bool) -> Result<(), &'static str> {
        let mut morceau = [0u8; 16384];
        let mut k = 0;
        let mut i = 0;
        while i < texte.len() {
            if pty && texte[i] == b'\n' {
                morceau[k] = b'\r';
                k += 1;
            }
            morceau[k] = texte[i];
            k += 1;
            i += 1;
            if k >= morceau.len() - 2 || i == texte.len() {
                let m = morceau;
                let kk = k;
                self.paquet(|w| {
                    w.u8(94).u32(canal).s(&m[..kk]);
                })?;
                k = 0;
            }
        }
        Ok(())
    }
}

/// Mène une session SSH complète sur `io`.
pub fn session<I: Io, S: Shell>(io: &mut I, t: &mut Tampons, cfg: &Config, sh: &mut S) -> Result<Action, &'static str> {
    t.lu_n = 0;
    let mut s = Session { io, t, tx: Sens::nouveau(), rx: Sens::nouveau() };

    // 1. Versions
    let mut v_s = [0u8; 64];
    v_s[..VERSION.len()].copy_from_slice(VERSION);
    let mut ligne = [0u8; 256];
    ligne[..VERSION.len()].copy_from_slice(VERSION);
    ligne[VERSION.len()..VERSION.len() + 2].copy_from_slice(b"\r\n");
    if !s.io.send(&ligne[..VERSION.len() + 2]) {
        return Err("envoi impossible");
    }
    let mut v_c = [0u8; 256];
    let v_c_n;
    loop {
        // une ligne
        let fin = loop {
            if let Some(p) = s.t.lu[..s.t.lu_n].iter().position(|&c| c == b'\n') {
                break p;
            }
            if s.t.lu_n >= 255 {
                return Err("ligne de version trop longue");
            }
            let k = s.io.recv(&mut s.t.lu[s.t.lu_n..s.t.lu_n + 1]);
            if k == 0 {
                return Err("connexion fermée");
            }
            s.t.lu_n += k;
        };
        let mut l = &s.t.lu[..fin];
        if l.last() == Some(&b'\r') {
            l = &l[..l.len() - 1];
        }
        if l.starts_with(b"SSH-") {
            v_c[..l.len()].copy_from_slice(l);
            v_c_n = l.len();
            s.consommer(fin + 1);
            break;
        }
        s.consommer(fin + 1);
    }

    // 2. KEXINIT
    let mut cookie = [0u8; 16];
    for c in cookie.chunks_mut(8) {
        c.copy_from_slice(&(cfg.alea)().to_le_bytes());
    }
    {
        let mut w = W { b: &mut s.t.i_s, n: 0 };
        w.u8(20).raw(&cookie);
        w.s(b"curve25519-sha256,curve25519-sha256@libssh.org,kex-strict-s-v00@openssh.com");
        w.s(b"ssh-ed25519");
        w.s(b"chacha20-poly1305@openssh.com").s(b"chacha20-poly1305@openssh.com");
        w.s(b"hmac-sha2-256").s(b"hmac-sha2-256");
        w.s(b"none").s(b"none");
        w.s(b"").s(b"");
        w.u8(0).u32(0);
        s.t.i_s_n = w.n;
    }
    let n = s.t.i_s_n;
    s.t.sortie[..n].copy_from_slice(&s.t.i_s[..n]);
    s.envoyer(n)?;

    let n = s.recevoir()?;
    if s.t.paquet[0] != 20 || n > s.t.i_c.len() {
        return Err("KEXINIT attendu");
    }
    s.t.i_c[..n].copy_from_slice(&s.t.paquet[..n]);
    s.t.i_c_n = n;
    let strict;
    {
        let mut r = R { b: &s.t.i_c[..n], i: 17 };
        let kex = r.s().ok_or("KEXINIT invalide")?;
        let hk = r.s().ok_or("KEXINIT invalide")?;
        let c1 = r.s().ok_or("KEXINIT invalide")?;
        let c2 = r.s().ok_or("KEXINIT invalide")?;
        if !(liste_contient(kex, "curve25519-sha256") || liste_contient(kex, "curve25519-sha256@libssh.org")) {
            return Err("pas d'échange de clés commun (curve25519-sha256)");
        }
        if !liste_contient(hk, "ssh-ed25519") {
            return Err("le client n'accepte pas les clés d'hôte ed25519");
        }
        if !liste_contient(c1, "chacha20-poly1305@openssh.com") || !liste_contient(c2, "chacha20-poly1305@openssh.com") {
            return Err("pas de chiffrement commun (chacha20-poly1305)");
        }
        strict = liste_contient(kex, "kex-strict-c-v00@openssh.com");
    }

    // 3. ECDH
    let n = s.recevoir()?;
    if s.t.paquet[0] != 30 {
        return Err("KEX_ECDH_INIT attendu");
    }
    let q_c: [u8; 32] = {
        let mut r = R { b: &s.t.paquet[1..n], i: 0 };
        r.s().ok_or("Q_C invalide")?.try_into().map_err(|_| "Q_C invalide")?
    };
    let mut graine = [0u8; 32];
    for c in graine.chunks_mut(8) {
        c.copy_from_slice(&(cfg.alea)().to_le_bytes());
    }
    let secret = StaticSecret::from(graine);
    let q_s = PublicKey::from(&secret);
    let k = secret.diffie_hellman(&PublicKey::from(q_c));
    if k.as_bytes().iter().all(|&b| b == 0) {
        return Err("clé publique du client invalide");
    }
    let hote = SigningKey::from_bytes(&cfg.graine_hote);
    let mut k_s = [0u8; 64];
    let k_s_n = {
        let mut w = W { b: &mut k_s, n: 0 };
        w.s(b"ssh-ed25519").s(hote.verifying_key().as_bytes());
        w.n
    };
    let mut k_mpint = [0u8; 40];
    let k_mpint_n = {
        let mut w = W { b: &mut k_mpint, n: 0 };
        w.mpint(k.as_bytes());
        w.n
    };
    let h: [u8; 32] = {
        let mut sh2 = Sha256::new();
        let mut tmp = [0u8; 4];
        let mut chaine = |d: &[u8], sh2: &mut Sha256| {
            tmp.copy_from_slice(&(d.len() as u32).to_be_bytes());
            sh2.update(tmp);
            sh2.update(d);
        };
        chaine(&v_c[..v_c_n], &mut sh2);
        chaine(VERSION, &mut sh2);
        chaine(&s.t.i_c[..s.t.i_c_n], &mut sh2);
        chaine(&s.t.i_s[..s.t.i_s_n], &mut sh2);
        chaine(&k_s[..k_s_n], &mut sh2);
        chaine(&q_c, &mut sh2);
        chaine(q_s.as_bytes(), &mut sh2);
        sh2.update(&k_mpint[..k_mpint_n]);
        sh2.finalize().into()
    };
    let session_id = h;
    let sig = hote.sign(&h);
    s.paquet(|w| {
        w.u8(31).s(&k_s[..k_s_n]).s(q_s.as_bytes());
        let mut sb = [0u8; 96];
        let mut ws = W { b: &mut sb, n: 0 };
        ws.s(b"ssh-ed25519").s(&sig.to_bytes());
        let nn = ws.n;
        w.s(&sb[..nn]);
    })?;

    // 4. NEWKEYS et dérivation des clés
    s.paquet(|w| {
        w.u8(21);
    })?;
    let derive = |lettre: u8| -> [u8; 64] {
        let mut a = Sha256::new();
        a.update(&k_mpint[..k_mpint_n]);
        a.update(h);
        a.update([lettre]);
        a.update(session_id);
        let k1: [u8; 32] = a.finalize().into();
        let mut b = Sha256::new();
        b.update(&k_mpint[..k_mpint_n]);
        b.update(h);
        b.update(k1);
        let k2: [u8; 32] = b.finalize().into();
        let mut out = [0u8; 64];
        out[..32].copy_from_slice(&k1);
        out[32..].copy_from_slice(&k2);
        out
    };
    let (c2s, s2c) = (derive(b'C'), derive(b'D'));
    s.tx.k_corps.copy_from_slice(&s2c[..32]);
    s.tx.k_long.copy_from_slice(&s2c[32..]);
    s.tx.actif = true;
    if strict {
        s.tx.seq = 0;
    }
    let n = s.recevoir()?;
    if n < 1 || s.t.paquet[0] != 21 {
        return Err("NEWKEYS attendu");
    }
    s.rx.k_corps.copy_from_slice(&c2s[..32]);
    s.rx.k_long.copy_from_slice(&c2s[32..]);
    s.rx.actif = true;
    if strict {
        s.rx.seq = 0;
    }

    // 5. Authentification puis canal
    let mut authentifie = false;
    let mut echecs = 0;
    let mut canal_pair: Option<u32> = None;
    let mut pty = false;
    let mut shell = false;
    let mut ligne_cmd = [0u8; 512];
    let mut ligne_n = 0usize;
    let fin_action = Action::Continue;
    let mut texte = [0u8; 8192];
    let mut vnc: Option<CanalVnc> = None;
    let mut bloc = [0u8; 16384];

    loop {
        if let Some(v) = vnc.as_mut() {
            // Envoi de l'image tant que la fenêtre du client le permet.
            loop {
                let max = (v.fenetre as usize).min(v.paquet_max as usize).min(bloc.len());
                if max == 0 {
                    break;
                }
                let k = sh.vnc_sortie(&mut bloc[..max]);
                if k == 0 {
                    break;
                }
                let pair = v.pair;
                s.paquet(|w| {
                    w.u8(94).u32(pair).s(&bloc[..k]);
                })?;
                v.fenetre -= k as u32;
            }
            if s.t.lu_n == 0 {
                match s.io.recv_delai(&mut s.t.lu[..], 15) {
                    None => continue,
                    Some(0) => {
                        sh.vnc_fermer();
                        return Err("connexion fermée");
                    }
                    Some(k) => s.t.lu_n = k,
                }
            }
        }
        let n = s.recevoir()?;
        let msg = s.t.paquet[0];
        let mut pq = [0u8; 4096];
        let nn = n.min(pq.len());
        pq[..nn].copy_from_slice(&s.t.paquet[..nn]);
        let mut r = R { b: &pq[1..nn], i: 0 };
        match msg {
            1 => return Ok(fin_action),        // DISCONNECT
            2 | 3 | 4 | 7 => {}                // IGNORE, UNIMPLEMENTED, DEBUG, EXT_INFO
            93 => {
                // WINDOW_ADJUST
                let dest = r.u32().unwrap_or(0);
                let plus = r.u32().unwrap_or(0);
                if dest == 1 {
                    if let Some(v) = vnc.as_mut() {
                        v.fenetre = v.fenetre.saturating_add(plus);
                    }
                }
            }
            5 => {
                // SERVICE_REQUEST
                let svc = r.s().ok_or("SERVICE_REQUEST invalide")?;
                if svc != b"ssh-userauth" {
                    return Err("service inconnu");
                }
                s.paquet(|w| {
                    w.u8(6).s(b"ssh-userauth");
                })?;
            }
            50 => {
                // USERAUTH_REQUEST
                let user = r.s().ok_or("requête invalide")?;
                let service = r.s().ok_or("requête invalide")?;
                let methode = r.s().ok_or("requête invalide")?;
                let mut ok = false;
                if methode == b"publickey" {
                    let avec_sig = r.bool().ok_or("requête invalide")?;
                    let alg = r.s().ok_or("requête invalide")?;
                    let blob = r.s().ok_or("requête invalide")?;
                    if let Some(pk) = cle_ed25519(blob).filter(|_| alg == b"ssh-ed25519") {
                        if cfg.cles_autorisees.contains(&pk) {
                            if !avec_sig {
                                let (a, b) = (alg, blob);
                                let mut ab = [0u8; 256];
                                let la = a.len();
                                ab[..la].copy_from_slice(a);
                                let lb = b.len().min(200);
                                ab[la..la + lb].copy_from_slice(&b[..lb]);
                                s.paquet(|w| {
                                    w.u8(60).s(&ab[..la]).s(&ab[la..la + lb]);
                                })?;
                                continue;
                            }
                            let sigblob = r.s().ok_or("requête invalide")?;
                            let mut rs = R { b: sigblob, i: 0 };
                            let sig_ok = (|| {
                                if rs.s()? != b"ssh-ed25519" {
                                    return None;
                                }
                                let sig = Signature::from_slice(rs.s()?).ok()?;
                                let mut signe = [0u8; 1024];
                                let sn = {
                                    let mut w = W { b: &mut signe, n: 0 };
                                    w.s(&session_id).u8(50).s(user).s(service).s(b"publickey").u8(1).s(alg).s(blob);
                                    w.n
                                };
                                VerifyingKey::from_bytes(&pk).ok()?.verify(&signe[..sn], &sig).ok()
                            })();
                            ok = sig_ok.is_some();
                        }
                    }
                }
                let mut j = [0u8; 160];
                let mut jw = crate::cmd::Tampon::new(&mut j);
                if ok {
                    authentifie = true;
                    let _ = write!(jw, "[ssh] connexion de « {} » (clé ed25519 vérifiée)", core::str::from_utf8(user).unwrap_or("?"));
                    sh.journal(jw.texte());
                    s.paquet(|w| {
                        w.u8(52);
                    })?;
                } else {
                    if methode != b"none" {
                        echecs += 1;
                    }
                    if echecs > 10 {
                        sh.journal("[ssh] trop d'échecs d'authentification : déconnexion");
                        return Err("trop d'échecs d'authentification");
                    }
                    s.paquet(|w| {
                        w.u8(51).s(b"publickey").u8(0);
                    })?;
                }
            }
            _ if !authentifie => return Err("message avant authentification"),
            80 => {
                // GLOBAL_REQUEST
                let _nom = r.s();
                if r.bool() == Some(true) {
                    s.paquet(|w| {
                        w.u8(82);
                    })?;
                }
            }
            90 => {
                // CHANNEL_OPEN
                let typ = r.s().ok_or("CHANNEL_OPEN invalide")?;
                let pair = r.u32().ok_or("CHANNEL_OPEN invalide")?;
                if typ == b"direct-tcpip" {
                    let fenetre = r.u32().unwrap_or(0);
                    let paquet_max = r.u32().unwrap_or(0).clamp(1024, 32768);
                    let hote = r.s().unwrap_or(b"");
                    let port = r.u32().unwrap_or(0);
                    let local = hote == b"localhost" || hote == b"127.0.0.1" || hote == b"::1";
                    if port == 5900 && local && vnc.is_none() && sh.vnc_ouvrir() {
                        sh.journal("[ssh] bureau à distance ouvert (VNC dans le tunnel chiffré)");
                        vnc = Some(CanalVnc { pair, fenetre, paquet_max, recu: 0 });
                        s.paquet(|w| {
                            w.u8(91).u32(pair).u32(1).u32(1 << 21).u32(32768);
                        })?;
                    } else {
                        s.paquet(|w| {
                            w.u8(92).u32(pair).u32(1).s(b"seul localhost:5900 (bureau a distance) est accessible").s(b"");
                        })?;
                    }
                    continue;
                }
                if typ != b"session" || canal_pair.is_some() {
                    s.paquet(|w| {
                        w.u8(92).u32(pair).u32(1).s(b"seules les sessions sont prises en charge").s(b"");
                    })?;
                    continue;
                }
                canal_pair = Some(pair);
                s.paquet(|w| {
                    w.u8(91).u32(pair).u32(0).u32(1 << 21).u32(32768);
                })?;
            }
            98 => {
                // CHANNEL_REQUEST
                let _dest = r.u32();
                let typ = r.s().unwrap_or(b"");
                let veut = r.bool().unwrap_or(false);
                let pair = canal_pair.ok_or("pas de canal")?;
                let mut ok = true;
                match typ {
                    b"pty-req" => pty = true,
                    b"shell" => shell = true,
                    b"exec" => {
                        let cmd = r.s().unwrap_or(b"");
                        let mut c = [0u8; 512];
                        let cl = cmd.len().min(512);
                        c[..cl].copy_from_slice(&cmd[..cl]);
                        if veut {
                            s.paquet(|w| {
                                w.u8(99).u32(pair);
                            })?;
                        }
                        let mut tw = crate::cmd::Tampon::new(&mut texte);
                        let action = sh.exec(core::str::from_utf8(&c[..cl]).unwrap_or("").trim(), &mut tw);
                        let tn = tw.len();
                        s.donnees(pair, &texte[..tn], pty)?;
                        s.paquet(|w| {
                            w.u8(98).u32(pair).s(b"exit-status").u8(0).u32(0);
                        })?;
                        s.paquet(|w| {
                            w.u8(96).u32(pair);
                        })?;
                        s.paquet(|w| {
                            w.u8(97).u32(pair);
                        })?;
                        if !matches!(action, Action::Continue) {
                            return Ok(action);
                        }
                        continue;
                    }
                    b"env" | b"window-change" => ok = typ == b"window-change",
                    _ => ok = false,
                }
                if veut {
                    s.paquet(|w| {
                        w.u8(if ok { 99 } else { 100 }).u32(pair);
                    })?;
                }
                if typ == b"shell" {
                    let accueil = b"R OS v0.1.0 \xe2\x80\x94 noyau Rcore (session SSH chiffr\xc3\xa9e)\nTapez \xc2\xab aide \xc2\xbb pour la liste des commandes, \xc2\xab quitter \xc2\xbb pour sortir.\n\nros> ";
                    s.donnees(pair, accueil, pty)?;
                }
            }
            94 => {
                // CHANNEL_DATA : frappes du client (mode shell) ou flux VNC
                let dest = r.u32().unwrap_or(0);
                let d = r.s().unwrap_or(b"");
                if dest == 1 {
                    if let Some(v) = vnc.as_mut() {
                        sh.vnc_recevoir(d);
                        v.recu += d.len() as u32;
                        if v.recu > 1 << 20 {
                            // rend la fenêtre de réception au client
                            let (pair, plus) = (v.pair, v.recu);
                            v.recu = 0;
                            s.paquet(|w| {
                                w.u8(93).u32(pair).u32(plus);
                            })?;
                        }
                    }
                    continue;
                }
                let pair = canal_pair.ok_or("pas de canal")?;
                if !shell {
                    continue;
                }
                // Plusieurs lignes peuvent arriver dans un même paquet : on les
                // traite toutes, une par une.
                let mut recu = [0u8; 4096];
                let rn = d.len().min(recu.len());
                recu[..rn].copy_from_slice(&d[..rn]);
                let mut i = 0;
                while i < rn {
                    let mut echo = [0u8; 4200];
                    let mut en = 0;
                    let mut executer = false;
                    let mut fin_session = false;
                    while i < rn && !executer && !fin_session {
                        let c = recu[i];
                        i += 1;
                        match c {
                            b'\r' | b'\n' => {
                                if c == b'\r' && recu.get(i) == Some(&b'\n') {
                                    i += 1;
                                }
                                executer = true;
                                echo[en..en + 2].copy_from_slice(b"\r\n");
                                en += 2;
                            }
                            0x7f | 0x08 => {
                                if ligne_n > 0 {
                                    ligne_n -= 1;
                                    while ligne_n > 0 && ligne_cmd[ligne_n] & 0xC0 == 0x80 {
                                        ligne_n -= 1;
                                    }
                                    echo[en..en + 3].copy_from_slice(b"\x08 \x08");
                                    en += 3;
                                }
                            }
                            0x03 => {
                                ligne_n = 0;
                                echo[en..en + 16].copy_from_slice(b"^C\r\nros> ");
                                en += 16;
                            }
                            0x04 if ligne_n == 0 => fin_session = true,
                            c if c >= 0x20 && ligne_n < ligne_cmd.len() => {
                                ligne_cmd[ligne_n] = c;
                                ligne_n += 1;
                                echo[en] = c;
                                en += 1;
                            }
                            _ => {}
                        }
                    }
                    if en > 0 {
                        let e = echo;
                        s.paquet(|w| {
                            w.u8(94).u32(pair).s(&e[..en]);
                        })?;
                    }
                    if fin_session {
                        s.paquet(|w| {
                            w.u8(96).u32(pair);
                        })?;
                        s.paquet(|w| {
                            w.u8(97).u32(pair);
                        })?;
                        return Ok(Action::Continue);
                    }
                    if !executer {
                        continue;
                    }
                    let mut c = [0u8; 512];
                    c[..ligne_n].copy_from_slice(&ligne_cmd[..ligne_n]);
                    let cl = ligne_n;
                    ligne_n = 0;
                    let mut tw = crate::cmd::Tampon::new(&mut texte);
                    let action = sh.exec(core::str::from_utf8(&c[..cl]).unwrap_or("").trim(), &mut tw);
                    let tn = tw.len();
                    s.donnees(pair, &texte[..tn], pty)?;
                    match action {
                        Action::Continue => s.donnees(pair, b"ros> ", pty)?,
                        Action::Quit => {
                            s.donnees(pair, b"Au revoir.\n", pty)?;
                            s.paquet(|w| {
                                w.u8(98).u32(pair).s(b"exit-status").u8(0).u32(0);
                            })?;
                            s.paquet(|w| {
                                w.u8(96).u32(pair);
                            })?;
                            s.paquet(|w| {
                                w.u8(97).u32(pair);
                            })?;
                            return Ok(Action::Continue);
                        }
                        Action::Reboot => {
                            s.donnees(pair, "Redémarrage…\n".as_bytes(), pty)?;
                            return Ok(Action::Reboot);
                        }
                    }
                }
            }
            96 => {} // EOF du client
            97 => {
                // CLOSE
                let dest = r.u32().unwrap_or(0);
                if dest == 1 {
                    if let Some(v) = vnc.take() {
                        sh.vnc_fermer();
                        sh.journal("[ssh] bureau à distance fermé");
                        let pair = v.pair;
                        s.paquet(|w| {
                            w.u8(97).u32(pair);
                        })?;
                    }
                    if canal_pair.is_some() {
                        continue;
                    }
                    return Ok(fin_action);
                }
                if vnc.is_some() {
                    // la session se ferme mais le tunnel VNC reste ouvert
                    if let Some(pair) = canal_pair.take() {
                        s.paquet(|w| {
                            w.u8(97).u32(pair);
                        })?;
                    }
                    continue;
                }
                if let Some(pair) = canal_pair {
                    let _ = s.paquet(|w| {
                        w.u8(97).u32(pair);
                    });
                }
                return Ok(fin_action);
            }
            _ => {
                let seq = s.rx.seq.wrapping_sub(1);
                s.paquet(|w| {
                    w.u8(3).u32(seq);
                })?;
            }
        }
    }
}
