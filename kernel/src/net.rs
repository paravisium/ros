//! Pile réseau minimale : Ethernet, ARP, IPv4, UDP (émission).
//!
//! Sert d'abord au journal à distance : R OS envoie tout ce qu'il affiche vers
//! une machine du réseau (paramètre `log=IP:port`), y compris en cas de panique.
//!
//! Paramètres de démarrage : `ip=A.B.C.D`, `gw=A.B.C.D` (facultatif), `log=A.B.C.D:PORT`.

use crate::rtl8168::Rtl8168;
use crate::sync::SpinLock;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use crate::{console, cpu, kprintln, pci};

type Ip = [u8; 4];

pub struct Net {
    nic: Rtl8168,
    ip: Ip,
    gw: Option<Ip>,
    dst: Ip,
    port: u16,
    dst_mac: Option<[u8; 6]>,
    ip_id: u16,
}

pub static NET: SpinLock<Option<Net>> = SpinLock::new(None);
/// Réinitialisations de la carte par la surveillance (débordement, réception figée).
static REINITS: AtomicUsize = AtomicUsize::new(0);
/// Octets du journal déjà envoyés.
static SENT: AtomicUsize = AtomicUsize::new(0);
static STREAMING: AtomicBool = AtomicBool::new(false);

/// Clé secrète du service distant (paramètre rkey=, 64 chiffres hexadécimaux).
pub static SECRET: SpinLock<Option<[u8; 32]>> = SpinLock::new(None);

/// Port UDP de réception (un seul pour l'instant) et sa file de datagrammes.
const QUEUE: usize = 4;
struct Datagram {
    len: usize,
    data: [u8; 1472],
    mac: [u8; 6],
    ip: Ip,
    port: u16,
}
struct Socket {
    port: u16,
    q: [Datagram; QUEUE],
    head: usize,
    len: usize,
    waiter: u32,
    /// Expéditeur du dernier datagramme remis au programme (cible des réponses).
    last: Option<([u8; 6], Ip, u16)>,
}
static SOCK: SpinLock<Socket> = SpinLock::new(Socket {
    port: 0,
    q: [const { Datagram { len: 0, data: [0; 1472], mac: [0; 6], ip: [0; 4], port: 0 } }; QUEUE],
    head: 0,
    len: 0,
    waiter: crate::sched::NONE,
    last: None,
});

// ---- Cache ARP, passerelle, DNS ----------------------------------------------

static ARP: SpinLock<[(Ip, [u8; 6]); 16]> = SpinLock::new([([0; 4], [0; 6]); 16]);
static ARP_SUIVANT: AtomicUsize = AtomicUsize::new(0);
/// Serveur DNS (paramètre dns=, par défaut Quad9 : pas de journalisation des IP).
static DNS: SpinLock<Ip> = SpinLock::new([9, 9, 9, 9]);
const PORT_DNS_LOCAL: u16 = 53535;
/// Serveur effectivement interrogé (principal ou box), pour valider la source des réponses.
static DNS_INTERROGE: SpinLock<Ip> = SpinLock::new([9, 9, 9, 9]);
struct ReponseDns {
    id: u16,
    data: [u8; 512],
    len: usize,
    attente: u32,
}
static REPONSE_DNS: SpinLock<ReponseDns> =
    SpinLock::new(ReponseDns { id: 0, data: [0; 512], len: 0, attente: crate::sched::NONE });

fn arp_noter(ip: Ip, mac: [u8; 6]) {
    let mut t = ARP.lock();
    if let Some(e) = t.iter_mut().find(|e| e.0 == ip) {
        e.1 = mac;
        return;
    }
    let i = ARP_SUIVANT.fetch_add(1, Ordering::Relaxed) % 16;
    t[i] = (ip, mac);
}

fn arp_chercher(ip: Ip) -> Option<[u8; 6]> {
    ARP.lock().iter().find(|e| e.0 == ip && ip != [0; 4]).map(|e| e.1)
}

/// Adresse MAC du prochain saut vers `ip` (passerelle si hors du réseau local),
/// avec requêtes ARP si nécessaire (2 s au plus). À appeler sans verrou réseau.
pub fn resoudre_mac(ip: Ip) -> Option<[u8; 6]> {
    let saut = {
        let g = NET.lock();
        let net = g.as_ref()?;
        if ip[..3] == net.ip[..3] { ip } else { net.gw? }
    };
    for essai in 0..20 {
        if let Some(m) = arp_chercher(saut) {
            return Some(m);
        }
        if essai % 4 == 0 {
            if let Some(net) = NET.lock().as_mut() {
                net.send_arp(1, [0xFF; 6], saut);
            }
        }
        crate::sched::sleep_ms(100);
    }
    None
}

/// Résout un nom de domaine en adresse IPv4 (enregistrement A).
pub fn resoudre_nom(nom: &str) -> Option<Ip> {
    if let Some(ip) = parse_ip(nom) {
        return Some(ip);
    }
    if nom.is_empty() || nom.len() > 253 {
        return None;
    }
    let principal = *DNS.lock();
    let gw = NET.lock().as_ref().and_then(|n| n.gw);
    let Some(mac) = resoudre_mac(principal) else {
        crate::kprintln!("[dns] passerelle introuvable (ARP sans réponse)");
        return None;
    };
    let me = crate::sched::current();
    for essai in 0..4 {
        // Deux essais vers le résolveur choisi, puis repli sur la box.
        let serveur = if essai < 2 { principal } else { gw.unwrap_or(principal) };
        *DNS_INTERROGE.lock() = serveur;
        let id = crate::arch::rdtsc() as u16;
        let mut q = [0u8; 300];
        q[0..2].copy_from_slice(&id.to_be_bytes());
        q[2] = 0x01; // récursion demandée
        q[5] = 1; // une question
        let mut i = 12;
        for etiquette in nom.split('.') {
            if etiquette.is_empty() || etiquette.len() > 63 {
                return None;
            }
            q[i] = etiquette.len() as u8;
            q[i + 1..i + 1 + etiquette.len()].copy_from_slice(etiquette.as_bytes());
            i += 1 + etiquette.len();
        }
        q[i] = 0;
        q[i + 1..i + 5].copy_from_slice(&[0, 1, 0, 1]); // type A, classe IN
        let qlen = i + 5;
        {
            let mut r = REPONSE_DNS.lock();
            r.id = id;
            r.len = 0;
            r.attente = me as u32;
        }
        if let Some(net) = NET.lock().as_mut() {
            net.send_udp_to(mac, serveur, PORT_DNS_LOCAL, 53, &q[..qlen]);
        }
        let fin = crate::cpu::now_us() + 2_000_000;
        while crate::cpu::now_us() < fin {
            let rep = {
                let r = REPONSE_DNS.lock();
                if r.len > 0 { Some((r.data, r.len)) } else { None }
            };
            if let Some((d, n)) = rep {
                return lire_reponse_dns(&d[..n], qlen);
            }
            crate::sched::sleep_ms(10);
        }
    }
    crate::kprintln!("[dns] aucune réponse ({}.{}.{}.{} puis la box)", principal[0], principal[1], principal[2], principal[3]);
    None
}

/// Première adresse A d'une réponse DNS.
fn lire_reponse_dns(d: &[u8], qlen: usize) -> Option<Ip> {
    if d.len() < 12 || d[3] & 0x0F != 0 {
        crate::kprintln!("[dns] réponse en erreur (code {})", d.get(3).map(|c| c & 0x0F).unwrap_or(0));
        return None; // erreur (nom inexistant, refus…)
    }
    let reponses = u16::from_be_bytes([d[6], d[7]]);
    let mut i = qlen;
    for _ in 0..reponses {
        // nom : pointeur de compression (2 octets) ou suite d'étiquettes
        if *d.get(i)? & 0xC0 == 0xC0 {
            i += 2;
        } else {
            while *d.get(i)? != 0 {
                i += 1 + d[i] as usize;
            }
            i += 1;
        }
        let typ = u16::from_be_bytes([*d.get(i)?, *d.get(i + 1)?]);
        let l = u16::from_be_bytes([*d.get(i + 8)?, *d.get(i + 9)?]) as usize;
        i += 10;
        if typ == 1 && l == 4 {
            return d.get(i..i + 4)?.try_into().ok();
        }
        i += l;
    }
    None
}

/// Ouvre le port UDP `port` en réception.
pub fn bind(port: u16) {
    SOCK.lock().port = port;
}

pub fn is_up() -> bool {
    NET.lock().is_some()
}

fn parse_ip(s: &str) -> Option<Ip> {
    let mut ip = [0u8; 4];
    let mut it = s.split('.');
    for b in ip.iter_mut() {
        *b = it.next()?.parse().ok()?;
    }
    if it.next().is_some() { None } else { Some(ip) }
}

fn param<'a>(cmdline: &'a str, key: &str) -> Option<&'a str> {
    cmdline.split_ascii_whitespace().find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
}

struct Mac<'a>(&'a [u8; 6]);
impl core::fmt::Display for Mac<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        let m = self.0;
        write!(f, "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
    }
}

struct IpFmt<'a>(&'a Ip);
impl core::fmt::Display for IpFmt<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        write!(f, "{}.{}.{}.{}", self.0[0], self.0[1], self.0[2], self.0[3])
    }
}

/// Initialise le réseau si `ip=` et `log=` sont fournis. Ne panique jamais :
/// en cas d'échec, R OS continue sans réseau.
pub fn init(cmdline: &str) {
    let (Some(ip), Some(log)) = (param(cmdline, "ip").and_then(parse_ip), param(cmdline, "log")) else {
        kprintln!("réseau       : désactivé (pas de ip=/log= sur la ligne de commande)");
        return;
    };
    let Some((dst, port)) = log.split_once(':').and_then(|(a, p)| Some((parse_ip(a)?, p.parse().ok()?))) else {
        kprintln!("réseau       : paramètre log= invalide");
        return;
    };
    let gw = param(cmdline, "gw").and_then(parse_ip);
    if let Some(d) = param(cmdline, "dns").and_then(parse_ip) {
        *DNS.lock() = d;
    }

    // 1. Cartes Realtek 8168 présentes.
    let (found, n) = pci::find::<4>(0x10EC, 0x8168);
    if n == 0 {
        kprintln!("réseau       : aucune carte RTL8168 trouvée");
        return;
    }
    let mut nics: [Option<Rtl8168>; 4] = [const { None }; 4];
    for (slot, a) in nics.iter_mut().zip(&found[..n]) {
        match Rtl8168::init(*a) {
            Ok(nic) => {
                kprintln!(
                    "réseau       : RTL8168 {:02x}:{:02x}.{} MAC {} XID {:03x}",
                    a.bus,
                    a.dev,
                    a.func,
                    Mac(&nic.mac),
                    nic.xid
                );
                *slot = Some(nic);
            }
            Err(e) => kprintln!("réseau       : RTL8168 {:02x}:{:02x}.{} : {}", a.bus, a.dev, a.func, e),
        }
    }

    // 2. Première carte dont le lien monte (négociation : jusqu'à 6 s).
    let t = cpu::now_us();
    let nic = loop {
        if let Some(i) = nics.iter().position(|c| c.as_ref().is_some_and(|c| c.link().up)) {
            break nics[i].take().unwrap();
        }
        if cpu::now_us() - t > 6_000_000 {
            kprintln!("réseau       : aucun lien Ethernet (câble ?)");
            return;
        }
    };
    let l = nic.link();
    kprintln!(
        "lien         : {:02x}:{:02x}.{} {} Mb/s {} (en {} ms)",
        nic.pci.bus,
        nic.pci.dev,
        nic.pci.func,
        l.mbps,
        if l.full_duplex { "duplex intégral" } else { "semi-duplex" },
        (cpu::now_us() - t) / 1000
    );

    let mut net = Net { nic, ip, gw, dst, port, dst_mac: None, ip_id: 1 };

    // 3. Résolution ARP de la destination (ou de la passerelle).
    let target = net.next_hop();
    let t = cpu::now_us();
    let mut last = 0;
    while net.dst_mac.is_none() {
        let now = cpu::now_us();
        if now - t > 3_000_000 {
            let (isr, cmd, misc, mcu) = net.nic.regs();
            kprintln!("réseau       : pas de réponse ARP de {}", IpFmt(&target));
            kprintln!(
                "diagnostic   : émis {} (dernier parti : {}), reçus {}, ISR={:#06x} CMD={:#04x} MISC={:#010x} MCU={:#04x}",
                net.nic.tx_count,
                if net.nic.last_tx_done() { "oui" } else { "non" },
                net.nic.rx_count,
                isr,
                cmd,
                misc,
                mcu
            );
            return;
        }
        if last == 0 || now - last > 250_000 {
            net.send_arp(1, [0xFF; 6], target);
            last = now;
        }
        net.poll();
    }
    kprintln!(
        "journal      : {} -> {}:{} (MAC {}, ARP {} µs)",
        IpFmt(&ip),
        IpFmt(&dst),
        port,
        Mac(net.dst_mac.as_ref().unwrap()),
        cpu::now_us() - t
    );
    kprintln!("diagnostic   : émis {}, reçus {}", net.nic.tx_count, net.nic.rx_count);
    *NET.lock() = Some(net);
    STREAMING.store(true, Ordering::Release);
}

impl Net {
    fn next_hop(&self) -> Ip {
        let same_subnet = self.ip[..3] == self.dst[..3]; // /24
        if same_subnet { self.dst } else { self.gw.unwrap_or(self.dst) }
    }

    fn send_arp(&mut self, op: u16, tha: [u8; 6], tpa: Ip) {
        let mut f = [0u8; 42];
        f[0..6].copy_from_slice(if op == 1 { &[0xFF; 6] } else { &tha });
        f[6..12].copy_from_slice(&self.nic.mac);
        f[12..14].copy_from_slice(&0x0806u16.to_be_bytes());
        f[14..22].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, op as u8]);
        f[22..28].copy_from_slice(&self.nic.mac);
        f[28..32].copy_from_slice(&self.ip);
        f[32..38].copy_from_slice(if op == 1 { &[0; 6] } else { &tha });
        f[38..42].copy_from_slice(&tpa);
        let _ = self.nic.send(&f);
    }

    /// Traite les trames reçues : répond aux requêtes ARP, apprend la MAC cible.
    pub fn poll(&mut self) {
        let mut f = [0u8; 1518];
        while let Some(n) = self.nic.recv(&mut f) {
            if n >= 42 && f[12..14] == [0x08, 0x00] {
                self.ipv4(&f[..n]);
                continue;
            }
            if n < 42 || f[12..14] != [0x08, 0x06] {
                continue;
            }
            let op = u16::from_be_bytes([f[20], f[21]]);
            let sha: [u8; 6] = f[22..28].try_into().unwrap();
            let spa: Ip = f[28..32].try_into().unwrap();
            let tpa: Ip = f[38..42].try_into().unwrap();
            if spa != [0; 4] {
                arp_noter(spa, sha);
            }
            if op == 2 && spa == self.next_hop() {
                self.dst_mac = Some(sha);
            }
            if op == 1 && tpa == self.ip {
                self.send_arp(2, sha, spa);
            }
        }
    }

    /// Datagramme UDP destiné au port ouvert : mis en file pour le programme.
    fn ipv4(&mut self, f: &[u8]) {
        let ip = &f[14..];
        let ihl = ((ip[0] & 0xF) as usize) * 4;
        let frag = u16::from_be_bytes([ip[6], ip[7]]) & 0x3FFF;
        if ip[0] >> 4 != 4 || ip[16..20] != self.ip || frag != 0 {
            return;
        }
        // Longueur IP exacte (les petites trames Ethernet sont complétées par des zéros).
        let tot = (u16::from_be_bytes([ip[2], ip[3]]) as usize).min(ip.len());
        if tot < ihl + 8 {
            return;
        }
        let ip = &ip[..tot];
        if ip[9] == 6 {
            let mac: [u8; 6] = f[6..12].try_into().unwrap();
            let src: Ip = ip[12..16].try_into().unwrap();
            crate::tcp::entree(self, mac, src, &ip[ihl..]);
            return;
        }
        if ip[9] == 1 && ip.len() >= ihl + 8 && ip[ihl] == 8 {
            // ICMP « echo request » → « echo reply » (ping)
            let mac: [u8; 6] = f[6..12].try_into().unwrap();
            let src: Ip = ip[12..16].try_into().unwrap();
            let mut rep = [0u8; 1480];
            let n = (ip.len() - ihl).min(1480);
            rep[..n].copy_from_slice(&ip[ihl..ihl + n]);
            rep[0] = 0;
            rep[2] = 0;
            rep[3] = 0;
            let cs = checksum(&rep[..n]);
            rep[2..4].copy_from_slice(&cs.to_be_bytes());
            self.send_ip(mac, src, 1, &rep[..n]);
            return;
        }
        if ip[9] != 17 {
            return;
        }
        let udp = &ip[ihl..];
        let dport = u16::from_be_bytes([udp[2], udp[3]]);
        let ulen = (u16::from_be_bytes([udp[4], udp[5]]) as usize).clamp(8, udp.len());
        let payload = &udp[8..ulen];
        if dport == PORT_DNS_LOCAL && payload.len() >= 12 && ip[12..16] == *DNS_INTERROGE.lock() {
            let mut r = REPONSE_DNS.lock();
            if u16::from_be_bytes([payload[0], payload[1]]) == r.id && payload.len() <= 512 {
                r.data[..payload.len()].copy_from_slice(payload);
                r.len = payload.len();
                let w = core::mem::replace(&mut r.attente, crate::sched::NONE);
                drop(r);
                if w != crate::sched::NONE {
                    crate::sched::wake(w as usize);
                }
            }
            return;
        }
        let waiter = {
            let mut s = SOCK.lock();
            if s.port == 0 || dport != s.port || s.len == QUEUE || payload.len() > 1472 {
                return;
            }
            let i = (s.head + s.len) % QUEUE;
            let d = &mut s.q[i];
            d.len = payload.len();
            d.data[..payload.len()].copy_from_slice(payload);
            d.mac.copy_from_slice(&f[6..12]);
            d.ip.copy_from_slice(&ip[12..16]);
            d.port = u16::from_be_bytes([udp[0], udp[1]]);
            s.len += 1;
            core::mem::replace(&mut s.waiter, crate::sched::NONE)
        };
        if waiter != crate::sched::NONE {
            crate::sched::wake(waiter as usize);
        }
    }

    pub fn send_udp(&mut self, payload: &[u8]) {
        let Some(dmac) = self.dst_mac else { return };
        let (dst, port) = (self.dst, self.port);
        self.send_udp_to(dmac, dst, port, port, payload);
    }

    pub fn ip(&self) -> Ip {
        self.ip
    }

    /// Envoie un paquet IPv4 (protocole `proto`) avec la charge `payload`.
    pub fn send_ip(&mut self, dmac: [u8; 6], dst: Ip, proto: u8, payload: &[u8]) {
        let payload = &payload[..payload.len().min(1480)];
        let mut f = [0u8; 1514];
        let tlen = 20 + payload.len();
        f[0..6].copy_from_slice(&dmac);
        f[6..12].copy_from_slice(&self.nic.mac);
        f[12..14].copy_from_slice(&0x0800u16.to_be_bytes());
        let ip = &mut f[14..34];
        ip[0] = 0x45;
        ip[2..4].copy_from_slice(&(tlen as u16).to_be_bytes());
        ip[4..6].copy_from_slice(&self.ip_id.to_be_bytes());
        ip[6] = 0x40; // ne pas fragmenter
        ip[8] = 64; // TTL
        ip[9] = proto;
        ip[12..16].copy_from_slice(&self.ip);
        ip[16..20].copy_from_slice(&dst);
        let sum = checksum(ip);
        ip[10..12].copy_from_slice(&sum.to_be_bytes());
        self.ip_id = self.ip_id.wrapping_add(1);
        f[34..34 + payload.len()].copy_from_slice(payload);
        let _ = self.nic.send(&f[..14 + tlen]);
    }

    pub fn send_udp_to(&mut self, dmac: [u8; 6], dst: Ip, sport: u16, dport: u16, payload: &[u8]) {
        let payload = &payload[..payload.len().min(1472)];
        let mut u = [0u8; 1480];
        let ulen = 8 + payload.len();
        u[0..2].copy_from_slice(&sport.to_be_bytes());
        u[2..4].copy_from_slice(&dport.to_be_bytes());
        u[4..6].copy_from_slice(&(ulen as u16).to_be_bytes());
        // somme de contrôle UDP = 0 : autorisé en IPv4
        u[8..ulen].copy_from_slice(payload);
        self.send_ip(dmac, dst, 17, &u[..ulen]);
    }
}

fn checksum(data: &[u8]) -> u16 {
    let mut s: u32 = 0;
    for c in data.chunks(2) {
        s += u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]) as u32;
    }
    while s >> 16 != 0 {
        s = (s & 0xFFFF) + (s >> 16);
    }
    !(s as u16)
}

/// Envoie la partie du journal pas encore transmise. Ne bloque jamais : si le
/// réseau est déjà utilisé (autre cœur, interruption), on réessaiera au prochain
/// affichage.
pub fn stream() {
    if !STREAMING.load(Ordering::Relaxed) {
        return;
    }
    let Some(mut guard) = NET.try_lock() else { return };
    let Some(net) = guard.as_mut() else { return };
    let mut chunk = [0u8; 1400];
    net.poll(); // vider la file de réception d'abord
    loop {
        let off = SENT.load(Ordering::Relaxed);
        let n = console::read_log(off, &mut chunk);
        if n == 0 {
            break;
        }
        net.send_udp(&chunk[..n]);
        SENT.store(off + n, Ordering::Relaxed);
        net.nic.flush_tx();
    }
}

/// Envoie tout ce qui reste du journal.
pub fn send_log() {
    stream();
}

/// Chemin de panique : libère les verrous de force puis envoie le journal.
pub fn panic_send_log() {
    unsafe { NET.force_unlock() };
    stream();
}

/// Description de l'état réseau (commande « reseau »).
pub fn describe(out: &mut crate::info::Buf) {
    use core::fmt::Write;
    // try_lock : si le verrou est resté pris, on le dit au lieu de bloquer le terminal.
    let t = cpu::now_us();
    let g = loop {
        if let Some(g) = NET.try_lock() {
            break g;
        }
        if cpu::now_us() - t > 200_000 {
            let _ = writeln!(out, "Réseau : VERROU OCCUPÉ depuis plus de 200 ms (journal envoyé {} / {} octets)",
                SENT.load(Ordering::Relaxed), console::log_total());
            return;
        }
    };
    match g.as_ref() {
        Some(net) => {
            let l = net.nic.link();
            let _ = writeln!(
                out,
                "Carte : RTL8168 {:02x}:{:02x}.{} MAC {} — lien {} ({} Mb/s)",
                net.nic.pci.bus,
                net.nic.pci.dev,
                net.nic.pci.func,
                Mac(&net.nic.mac),
                if l.up { "actif" } else { "COUPÉ" },
                l.mbps
            );
            let _ = writeln!(out, "  IP {} — journal envoyé à {}:{}", IpFmt(&net.ip), IpFmt(&net.dst), net.port);
            if let Some(gw) = net.gw {
                let _ = writeln!(out, "  passerelle {} — DNS {}", IpFmt(&gw), IpFmt(&DNS.lock()));
            }
            let _ = writeln!(
                out,
                "  trames émises {}, reçues {} — émissions bloquées {}, réinitialisations {}",
                net.nic.tx_count,
                net.nic.rx_count,
                net.nic.tx_stalls,
                net.nic.tx_resets
            );
            let (isr, cmd, misc, mcu) = net.nic.regs();
            let _ = writeln!(out, "  registres : ISR={:#06x} CMD={:#04x} MISC={:#010x} MCU={:#04x}", isr, cmd, misc, mcu);
            let _ = writeln!(out, "  journal : {} octets envoyés sur {}", SENT.load(Ordering::Relaxed), console::log_total());
            let _ = writeln!(out, "  réinitialisations par la surveillance : {}", REINITS.load(Ordering::Relaxed));
        }
        None => {
            let _ = writeln!(out, "Réseau inactif.");
        }
    }
}

/// Tâche noyau : vide la file de réception (et répond à l'ARP) toutes les 20 ms,
/// puis envoie ce qui reste du journal.
extern "C" fn net_task(_: u64) -> ! {
    let mut tours = 0u32;
    let mut dernier_rx = 0u64;
    let mut immobile = 0u32; // secondes sans réception
    loop {
        tours = tours.wrapping_add(1);
        // Toutes les secondes : débordement de la file de réception, ou plus rien
        // reçu depuis 5 s (le réseau local n'est jamais silencieux) → réinitialisation.
        if tours % 200 == 0 {
            let mut raison: Option<&str> = None;
            if let Some(mut g) = NET.try_lock() {
                if let Some(net) = g.as_mut() {
                    let deborde = net.nic.acquitter();
                    if net.nic.rx_count == dernier_rx {
                        immobile += 1;
                    } else {
                        immobile = 0;
                    }
                    dernier_rx = net.nic.rx_count;
                    if deborde || immobile >= 5 {
                        raison = Some(if deborde { "file de réception débordée" } else { "plus rien reçu depuis 5 s" });
                        let (pci, tx, rx) = (net.nic.pci, net.nic.tx_count, net.nic.rx_count);
                        if let Ok(mut nic) = crate::rtl8168::Rtl8168::init(pci) {
                            nic.tx_count = tx;
                            nic.rx_count = rx;
                            net.nic = nic;
                        }
                        immobile = 0;
                    }
                }
            }
            if let Some(r) = raison {
                let n = REINITS.fetch_add(1, Ordering::Relaxed) + 1;
                crate::kprintln!("[réseau] carte réinitialisée ({}), n°{}", r, n);
            }
        }
        if tours % 2000 == 0 {
            // ~10 s : ARP gratuit (lien actif, tables ARP du réseau à jour)
            if let Some(mut g) = NET.try_lock() {
                if let Some(net) = g.as_mut() {
                    let ip = net.ip;
                    net.send_arp(1, [0xFF; 6], ip);
                }
            }
        }
        if let Some(mut g) = NET.try_lock() {
            if let Some(net) = g.as_mut() {
                net.poll();
                crate::tcp::minuterie(net);
            }
        }
        stream();
        crate::sched::sleep_ms(5);
    }
}

pub fn start_task(cpu: usize) {
    if NET.lock().is_some() {
        crate::sched::spawn("reseau", net_task, 0, cpu);
    }
}

/// Réception bloquante d'un datagramme du port ouvert (appel système).
pub fn recv_blocking(out: &mut [u8]) -> usize {
    use crate::sched::{self, BLOCKED, TASKS};
    let me = sched::current();
    loop {
        {
            let mut s = SOCK.lock();
            if s.len > 0 {
                let h = s.head;
                let n = s.q[h].len.min(out.len());
                out[..n].copy_from_slice(&s.q[h].data[..n]);
                s.last = Some((s.q[h].mac, s.q[h].ip, s.q[h].port));
                s.head = (h + 1) % QUEUE;
                s.len -= 1;
                return n;
            }
            TASKS[me].state.store(BLOCKED, Ordering::Release);
            s.waiter = me as u32;
        }
        sched::schedule();
    }
}

/// Répond à l'expéditeur du dernier datagramme reçu.
pub fn reply(data: &[u8]) -> bool {
    let (port, last) = {
        let s = SOCK.lock();
        (s.port, s.last)
    };
    let Some((mac, ip, dport)) = last else { return false };
    let mut g = NET.lock();
    let Some(net) = g.as_mut() else { return false };
    net.send_udp_to(mac, ip, port, dport, data);
    net.nic.flush_tx();
    true
}

/// Lit `rkey=<64 hex>` dans la ligne de commande.
pub fn set_secret_from(cmdline: &str) {
    let Some(h) = param(cmdline, "rkey") else { return };
    if h.len() != 64 {
        return;
    }
    let mut k = [0u8; 32];
    for (i, b) in k.iter_mut().enumerate() {
        match u8::from_str_radix(&h[2 * i..2 * i + 2], 16) {
            Ok(v) => *b = v,
            Err(_) => return,
        }
    }
    *SECRET.lock() = Some(k);
}
