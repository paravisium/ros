//! TCP : jusqu'à 8 connexions (une écoute serveur pour SSH + connexions sortantes).
//!
//! Poignée de main dans les deux sens, données dans l'ordre (les segments hors
//! séquence sont ignorés et ré-acquittés), fenêtre du pair respectée,
//! retransmission « go-back-N » au bout de 300 ms, fermeture.
//! Chaque connexion appartient à une tâche : aucune autre ne peut y lire ou écrire.
//! Une connexion est désignée par un « numéro » = (emplacement << 48) | génération.
//! Ordre des verrous : NET puis l'emplacement TCP, toujours.

use crate::net::Net;
use crate::sched::{self, BLOCKED, NONE, TASKS};
use crate::sync::SpinLock;
use core::sync::atomic::Ordering;

const FIN: u8 = 1;
const SYN: u8 = 2;
const RST: u8 = 4;
const PSH: u8 = 8;
const ACK: u8 = 16;

const BUF: usize = 64 * 1024;
const MSS: usize = 1400;
pub const EMPLACEMENTS: usize = 8;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Etat {
    Ferme,
    Ecoute,
    SynRecu,
    SynEnvoye,
    Etabli,
    /// Le pair a fermé (FIN reçu) ; on peut encore envoyer.
    AttenteFermeture,
    /// Nous avons envoyé FIN, on attend son acquittement.
    DernierAck,
}

pub struct Tcp {
    pub port: u16,
    pub etat: Etat,
    /// Emplacement d'écoute (SSH) : revient en écoute après chaque connexion.
    ecoute: bool,
    mac: [u8; 6],
    ip: [u8; 4],
    pport: u16,
    snd_una: u32,
    snd_nxt: u32,
    rcv_nxt: u32,
    fenetre_pair: u32,
    rx: [u8; BUF],
    rx_tete: usize,
    rx_len: usize,
    tx: [u8; BUF],
    tx_tete: usize,
    tx_len: usize,
    tx_envoi: usize,
    fin_a_envoyer: bool,
    fin_envoye: bool,
    rx_fin: bool,
    dernier_envoi: u64,
    essais_syn: u32,
    attente: u32,
    pub generation: u64,
    /// Tâche propriétaire de la connexion courante (NONE = aucune).
    proprietaire: u32,
}

const TCP_INIT: Tcp = Tcp {
    port: 0,
    etat: Etat::Ferme,
    ecoute: false,
    mac: [0; 6],
    ip: [0; 4],
    pport: 0,
    snd_una: 0,
    snd_nxt: 0,
    rcv_nxt: 0,
    fenetre_pair: 0,
    rx: [0; BUF],
    rx_tete: 0,
    rx_len: 0,
    tx: [0; BUF],
    tx_tete: 0,
    tx_len: 0,
    tx_envoi: 0,
    fin_a_envoyer: false,
    fin_envoye: false,
    rx_fin: false,
    dernier_envoi: 0,
    essais_syn: 0,
    attente: NONE,
    generation: 0,
    proprietaire: NONE,
};

pub static TCP: [SpinLock<Tcp>; EMPLACEMENTS] = [const { SpinLock::new(TCP_INIT) }; EMPLACEMENTS];

fn avant(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

fn reveiller(t: &mut Tcp) {
    let w = core::mem::replace(&mut t.attente, NONE);
    if w != NONE {
        sched::wake(w as usize);
    }
}

fn numero(slot: usize, t: &Tcp) -> u64 {
    ((slot as u64) << 48) | (t.generation & 0xFFFF_FFFF_FFFF)
}

fn decoder(numero: u64) -> Option<(usize, u64)> {
    let slot = (numero >> 48) as usize;
    (slot < EMPLACEMENTS).then_some((slot, numero & 0xFFFF_FFFF_FFFF))
}

/// L'emplacement 0 écoute sur `port` (serveur SSH).
pub fn ecouter(port: u16) {
    let mut t = TCP[0].lock();
    t.port = port;
    t.ecoute = true;
    t.etat = Etat::Ecoute;
}

impl Tcp {
    fn reinit(&mut self) {
        self.etat = if self.ecoute { Etat::Ecoute } else { Etat::Ferme };
        self.rx_len = 0;
        self.tx_len = 0;
        self.tx_envoi = 0;
        self.fin_a_envoyer = false;
        self.fin_envoye = false;
        self.rx_fin = false;
        self.proprietaire = NONE;
        reveiller(self);
    }

    fn fenetre_locale(&self) -> u16 {
        (BUF - self.rx_len).min(65535) as u16
    }

    fn ouvert(&self) -> bool {
        matches!(self.etat, Etat::Etabli | Etat::AttenteFermeture | Etat::DernierAck)
    }
}

fn segment(net: &mut Net, t: &Tcp, seq: u32, drapeaux: u8, donnees: &[u8]) {
    brut(net, t.mac, t.ip, t.port, t.pport, seq, t.rcv_nxt, drapeaux, t.fenetre_locale(), donnees);
}

#[allow(clippy::too_many_arguments)]
fn brut(net: &mut Net, mac: [u8; 6], ip: [u8; 4], sport: u16, dport: u16, seq: u32, ack: u32, drapeaux: u8, fenetre: u16, donnees: &[u8]) {
    let opt: &[u8] = if drapeaux & SYN != 0 { &[2, 4, (MSS >> 8) as u8, MSS as u8] } else { &[] };
    let hl = 20 + opt.len();
    let mut seg = [0u8; 20 + 4 + MSS];
    seg[0..2].copy_from_slice(&sport.to_be_bytes());
    seg[2..4].copy_from_slice(&dport.to_be_bytes());
    seg[4..8].copy_from_slice(&seq.to_be_bytes());
    seg[8..12].copy_from_slice(&ack.to_be_bytes());
    seg[12] = ((hl / 4) as u8) << 4;
    seg[13] = drapeaux;
    seg[14..16].copy_from_slice(&fenetre.to_be_bytes());
    seg[20..hl].copy_from_slice(opt);
    seg[hl..hl + donnees.len()].copy_from_slice(donnees);
    let n = hl + donnees.len();
    let cs = checksum(net.ip(), ip, &seg[..n]);
    seg[16..18].copy_from_slice(&cs.to_be_bytes());
    net.send_ip(mac, ip, 6, &seg[..n]);
}

fn checksum(src: [u8; 4], dst: [u8; 4], seg: &[u8]) -> u16 {
    let mut s: u32 = 0;
    let mut add = |b: &[u8]| {
        for c in b.chunks(2) {
            s += u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]) as u32;
        }
    };
    add(&src);
    add(&dst);
    add(&[0, 6]);
    add(&(seg.len() as u16).to_be_bytes());
    add(seg);
    while s >> 16 != 0 {
        s = (s & 0xFFFF) + (s >> 16);
    }
    !(s as u16)
}

/// Envoie ce qui peut l'être (données en attente, FIN).
fn sortie(net: &mut Net, t: &mut Tcp) {
    if !t.ouvert() {
        return;
    }
    while t.tx_envoi < t.tx_len && (t.tx_envoi as u32) < t.fenetre_pair.max(MSS as u32) {
        let n = (t.tx_len - t.tx_envoi).min(MSS);
        let mut d = [0u8; MSS];
        for (k, b) in d[..n].iter_mut().enumerate() {
            *b = t.tx[(t.tx_tete + t.tx_envoi + k) % BUF];
        }
        let seq = t.snd_una.wrapping_add(t.tx_envoi as u32);
        segment(net, t, seq, ACK | PSH, &d[..n]);
        t.tx_envoi += n;
        t.snd_nxt = t.snd_una.wrapping_add(t.tx_envoi as u32);
        t.dernier_envoi = crate::cpu::now_us();
    }
    if t.fin_a_envoyer && !t.fin_envoye && t.tx_len == 0 {
        segment(net, t, t.snd_nxt, FIN | ACK, &[]);
        t.snd_nxt = t.snd_nxt.wrapping_add(1);
        t.fin_envoye = true;
        t.etat = Etat::DernierAck;
        t.dernier_envoi = crate::cpu::now_us();
    }
}

/// Retransmissions et délais (appelée par la tâche réseau).
pub fn minuterie(net: &mut Net) {
    let maintenant = crate::cpu::now_us();
    for s in TCP.iter() {
        let mut t = s.lock();
        match t.etat {
            Etat::DernierAck if maintenant - t.dernier_envoi > 3_000_000 => t.reinit(),
            Etat::SynEnvoye if maintenant - t.dernier_envoi > 1_000_000 => {
                if t.essais_syn >= 5 {
                    t.reinit(); // pas de réponse : la connexion échoue
                } else {
                    t.essais_syn += 1;
                    t.dernier_envoi = maintenant;
                    let iss = t.snd_una;
                    let t2 = &*t;
                    segment(net, t2, iss, SYN, &[]);
                }
            }
            _ if t.tx_envoi > 0 && maintenant - t.dernier_envoi > 300_000 => {
                t.tx_envoi = 0;
                let t2 = &mut *t;
                sortie(net, t2);
            }
            _ => {}
        }
    }
}

/// Segment reçu.
pub fn entree(net: &mut Net, mac: [u8; 6], ip_src: [u8; 4], seg: &[u8]) {
    if seg.len() < 20 {
        return;
    }
    let sport = u16::from_be_bytes([seg[0], seg[1]]);
    let dport = u16::from_be_bytes([seg[2], seg[3]]);
    let seq = u32::from_be_bytes(seg[4..8].try_into().unwrap());
    let ack = u32::from_be_bytes(seg[8..12].try_into().unwrap());
    let hl = ((seg[12] >> 4) as usize) * 4;
    let dr = seg[13];
    let fen = u16::from_be_bytes([seg[14], seg[15]]) as u32;
    if hl < 20 || hl > seg.len() {
        return;
    }
    let donnees = &seg[hl..];

    // 1. Connexion existante (même pair), sinon emplacement en écoute.
    let slot = TCP.iter().position(|s| {
        let t = s.lock();
        t.port == dport && t.ip == ip_src && t.pport == sport && t.etat != Etat::Ferme && t.etat != Etat::Ecoute
    });
    let slot = match slot {
        Some(s) => s,
        None => {
            let l = &TCP[0];
            let mut t = l.lock();
            if dr & SYN == 0 || !t.ecoute || t.port != dport {
                // Rien pour ce segment : on le refuse (sauf s'il s'agit déjà d'un RST).
                drop(t);
                if dr & RST == 0 {
                    brut(net, mac, ip_src, dport, sport, ack, seq.wrapping_add(donnees.len() as u32 + (dr & (SYN | FIN) != 0) as u32), RST | ACK, 0, &[]);
                }
                return;
            }
            // Une connexion qui se termine cède la place.
            if t.fin_a_envoyer || matches!(t.etat, Etat::DernierAck | Etat::AttenteFermeture) {
                t.reinit();
            }
            if t.etat != Etat::Ecoute {
                drop(t);
                let p = dport;
                brut(net, mac, ip_src, p, sport, 0, seq.wrapping_add(1), RST | ACK, 0, &[]);
                return;
            }
            t.mac = mac;
            t.ip = ip_src;
            t.pport = sport;
            t.rcv_nxt = seq.wrapping_add(1);
            let iss = crate::arch::rdtsc() as u32;
            t.snd_una = iss;
            t.snd_nxt = iss.wrapping_add(1);
            t.fenetre_pair = fen;
            t.generation += 1;
            t.etat = Etat::SynRecu;
            let t2 = &*t;
            segment(net, t2, iss, SYN | ACK, &[]);
            return;
        }
    };

    let mut t = TCP[slot].lock();
    if dr & RST != 0 {
        t.reinit();
        return;
    }
    t.fenetre_pair = fen;

    // Connexion sortante : réponse SYN-ACK du serveur.
    if t.etat == Etat::SynEnvoye {
        if dr & SYN != 0 && dr & ACK != 0 && ack == t.snd_una.wrapping_add(1) {
            t.rcv_nxt = seq.wrapping_add(1);
            t.snd_una = ack;
            t.snd_nxt = ack;
            t.etat = Etat::Etabli;
            let t2 = &*t;
            segment(net, t2, t2.snd_nxt, ACK, &[]);
            reveiller(&mut t);
        }
        return;
    }
    if dr & SYN != 0 {
        if t.etat == Etat::SynRecu {
            let iss = t.snd_una;
            let t2 = &*t;
            segment(net, t2, iss, SYN | ACK, &[]); // SYN retransmis par le client
        }
        return;
    }
    if dr & ACK != 0 {
        if t.etat == Etat::SynRecu && ack == t.snd_una.wrapping_add(1) {
            t.snd_una = ack;
            t.snd_nxt = ack;
            t.etat = Etat::Etabli;
            reveiller(&mut t);
        } else if avant(t.snd_una, ack) && !avant(t.snd_nxt, ack) {
            let mut acq = ack.wrapping_sub(t.snd_una) as usize;
            if t.fin_envoye && ack == t.snd_nxt {
                acq = acq.saturating_sub(1);
                t.snd_una = ack;
                let n = acq.min(t.tx_len);
                t.tx_tete = (t.tx_tete + n) % BUF;
                t.tx_len -= n;
                t.tx_envoi = 0;
                t.reinit();
                return;
            }
            let n = acq.min(t.tx_len);
            t.tx_tete = (t.tx_tete + n) % BUF;
            t.tx_len -= n;
            t.tx_envoi = t.tx_envoi.saturating_sub(n);
            t.snd_una = ack;
            reveiller(&mut t);
        }
    }
    if !t.ouvert() {
        return;
    }
    let mut a_acquitter = false;
    if !donnees.is_empty() {
        if seq == t.rcv_nxt && donnees.len() <= BUF - t.rx_len {
            for &b in donnees {
                let i = (t.rx_tete + t.rx_len) % BUF;
                t.rx[i] = b;
                t.rx_len += 1;
            }
            t.rcv_nxt = t.rcv_nxt.wrapping_add(donnees.len() as u32);
            reveiller(&mut t);
        }
        a_acquitter = true;
    }
    if dr & FIN != 0 && seq.wrapping_add(donnees.len() as u32) == t.rcv_nxt {
        t.rcv_nxt = t.rcv_nxt.wrapping_add(1);
        t.rx_fin = true;
        if t.etat == Etat::Etabli {
            t.etat = Etat::AttenteFermeture;
        }
        reveiller(&mut t);
        a_acquitter = true;
    }
    if a_acquitter {
        let t2 = &*t;
        segment(net, t2, t2.snd_nxt, ACK, &[]);
    }
    let t2 = &mut *t;
    sortie(net, t2);
}

// ---- Interface pour les appels système -------------------------------------

/// Vérifie que la connexion `numero` est vivante et appartient à la tâche courante.
fn a_moi(t: &Tcp, ge: u64) -> bool {
    (t.generation & 0xFFFF_FFFF_FFFF) == ge && t.proprietaire == sched::current() as u32
}

/// Attend une NOUVELLE connexion sur l'emplacement d'écoute ; renvoie son numéro.
pub fn accepter(precedente: u64) -> u64 {
    let me = sched::current();
    loop {
        {
            let mut t = TCP[0].lock();
            if t.etat == Etat::Etabli && !t.fin_a_envoyer && numero(0, &t) != precedente {
                t.proprietaire = me as u32;
                return numero(0, &t);
            }
            TASKS[me].state.store(BLOCKED, Ordering::Release);
            t.attente = me as u32;
        }
        sched::schedule();
    }
}

/// Ouvre une connexion sortante vers ip:port ; renvoie son numéro (ou None).
pub fn connecter(ip: [u8; 4], port: u16) -> Option<u64> {
    let mac = crate::net::resoudre_mac(ip)?;
    let me = sched::current();
    let slot = {
        let mut g = crate::net::NET.lock();
        let net = g.as_mut()?;
        let slot = (1..EMPLACEMENTS).find(|&s| TCP[s].lock().etat == Etat::Ferme)?;
        let mut t = TCP[slot].lock();
        t.reinit();
        t.ecoute = false;
        t.port = 49152 + (crate::arch::rdtsc() as u16 % 16000);
        t.mac = mac;
        t.ip = ip;
        t.pport = port;
        let iss = crate::arch::rdtsc() as u32;
        t.snd_una = iss;
        t.snd_nxt = iss.wrapping_add(1);
        t.rcv_nxt = 0;
        t.fenetre_pair = MSS as u32;
        t.generation += 1;
        t.proprietaire = me as u32;
        t.essais_syn = 0;
        t.dernier_envoi = crate::cpu::now_us();
        t.etat = Etat::SynEnvoye;
        let t2 = &*t;
        segment(net, t2, iss, SYN, &[]);
        slot
    };
    loop {
        {
            let mut t = TCP[slot].lock();
            match t.etat {
                Etat::Etabli => return Some(numero(slot, &t)),
                Etat::SynEnvoye => {
                    TASKS[me].state.store(BLOCKED, Ordering::Release);
                    t.attente = me as u32;
                }
                _ => return None,
            }
        }
        sched::schedule();
    }
}

/// Lit des données ; 0 = connexion fermée (ou n'appartenant pas à la tâche).
/// Reçoit des données ; `None` si `delai_ms` (≠ 0) s'écoule sans rien recevoir.
pub fn recevoir(numero: u64, out: &mut [u8], delai_ms: u64) -> Option<usize> {
    let Some((slot, ge)) = decoder(numero) else { return Some(0) };
    let me = sched::current();
    let echeance = if delai_ms == 0 { 0 } else { crate::arch::rdtsc() + delai_ms * 1000 * crate::cpu::TSC_MHZ.load(Ordering::Relaxed) };
    loop {
        if echeance != 0 && crate::arch::rdtsc() >= echeance {
            return None;
        }
        {
            let mut t = TCP[slot].lock();
            if !a_moi(&t, ge) {
                return Some(0);
            }
            if t.rx_len > 0 {
                let n = t.rx_len.min(out.len());
                for o in out[..n].iter_mut() {
                    *o = t.rx[t.rx_tete];
                    t.rx_tete = (t.rx_tete + 1) % BUF;
                    t.rx_len -= 1;
                }
                return Some(n);
            }
            if t.rx_fin || !matches!(t.etat, Etat::Etabli | Etat::AttenteFermeture) {
                return Some(0);
            }
            TASKS[me].state.store(BLOCKED, Ordering::Release);
            if echeance != 0 {
                TASKS[me].wake_at.store(echeance, Ordering::Release);
            }
            t.attente = me as u32;
        }
        sched::schedule();
        TASKS[me].wake_at.store(0, Ordering::Relaxed);
    }
}

/// Met des données en file d'envoi (bloque si le tampon est plein).
pub fn envoyer(numero: u64, data: &[u8]) -> bool {
    let Some((slot, ge)) = decoder(numero) else { return false };
    let me = sched::current();
    let mut fait = 0;
    while fait < data.len() {
        {
            let mut g = crate::net::NET.lock();
            let Some(net) = g.as_mut() else { return false };
            let mut t = TCP[slot].lock();
            if !a_moi(&t, ge) || !matches!(t.etat, Etat::Etabli | Etat::AttenteFermeture) {
                return false;
            }
            let place = BUF - t.tx_len;
            let n = place.min(data.len() - fait);
            for &b in &data[fait..fait + n] {
                let i = (t.tx_tete + t.tx_len) % BUF;
                t.tx[i] = b;
                t.tx_len += 1;
            }
            fait += n;
            let t2 = &mut *t;
            sortie(net, t2);
            if fait == data.len() {
                return true;
            }
            TASKS[me].state.store(BLOCKED, Ordering::Release);
            t.attente = me as u32;
        }
        sched::schedule();
    }
    true
}

/// Ferme la connexion (FIN après l'envoi des données en attente).
pub fn fermer(numero: u64) {
    let Some((slot, ge)) = decoder(numero) else { return };
    let mut g = crate::net::NET.lock();
    let Some(net) = g.as_mut() else { return };
    let mut t = TCP[slot].lock();
    if !a_moi(&t, ge) {
        return;
    }
    if matches!(t.etat, Etat::Etabli | Etat::AttenteFermeture) {
        t.fin_a_envoyer = true;
        let t2 = &mut *t;
        sortie(net, t2);
    } else if matches!(t.etat, Etat::SynRecu | Etat::SynEnvoye) {
        t.reinit();
    }
}

/// Libère les connexions d'une tâche terminée.
pub fn liberer_tache(id: usize) {
    for s in TCP.iter() {
        let mut t = s.lock();
        if t.proprietaire == id as u32 && t.etat != Etat::Ecoute {
            t.reinit();
        }
    }
}
