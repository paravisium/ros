//! Capacités : chaque tâche possède une table de « poignées » (handles). Une
//! poignée désigne un objet du noyau et les droits accordés dessus. Un appel
//! système ne peut agir que sur un objet dont la tâche détient la poignée, avec
//! les droits requis. Il n'existe aucun nom global (pas de chemin, pas de PID).

pub const R_WRITE: u8 = 1 << 0;
pub const R_SEND: u8 = 1 << 1;
pub const R_RECV: u8 = 1 << 2;
pub const R_READ: u8 = 1 << 3;

pub const E_NOSYS: i64 = -1;
pub const E_NOCAP: i64 = -2;
pub const E_RIGHTS: i64 = -3;
pub const E_FAULT: i64 = -4;
pub const E_INVAL: i64 = -5;

pub fn error_name(e: i64) -> &'static str {
    match e {
        E_NOSYS => "appel inconnu",
        E_NOCAP => "poignée inexistante",
        E_RIGHTS => "droits insuffisants",
        E_FAULT => "adresse invalide",
        E_INVAL => "argument invalide",
        _ => "?",
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Object {
    Empty,
    /// Écriture sur la console du noyau.
    Console,
    /// Point de rendez-vous IPC.
    Endpoint(u16),
    /// Lecture des touches du clavier.
    Keyboard,
    /// Lecture des informations système (mémoire, tâches, matériel).
    SysInfo,
    /// Redémarrage de la machine.
    Power,
    /// Port UDP : recevoir (lecture) et répondre à l'expéditeur (écriture).
    NetPort(u16),
    /// Clé secrète d'authentification (lecture).
    Secret,
    /// Écran graphique : projection du framebuffer dans l'espace du programme.
    Framebuffer,
    /// Événements clavier et souris.
    Input,
    /// Zone de mémoire partagée (lecture ou lecture-écriture).
    SharedMem(u16),
    /// Fichiers RFS (lecture, écriture).
    Files,
    /// Port TCP en écoute (accepter / recevoir / envoyer).
    TcpPort(u16),
    /// Client réseau : connexions TCP sortantes et résolution DNS.
    NetClient,
}

impl Object {
    pub fn nom(&self) -> &'static str {
        match self {
            Object::Empty => "vide",
            Object::Console => "écran",
            Object::Endpoint(_) => "point de rendez-vous IPC",
            Object::Keyboard => "clavier",
            Object::SysInfo => "informations système",
            Object::Power => "redémarrage",
            Object::NetPort(_) => "port réseau UDP",
            Object::Secret => "clé secrète",
            Object::Framebuffer => "écran graphique",
            Object::Input => "entrées (clavier, souris)",
            Object::SharedMem(_) => "mémoire partagée",
            Object::Files => "fichiers",
            Object::TcpPort(_) => "port réseau TCP",
            Object::NetClient => "client réseau (TCP sortant, DNS)",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Cap {
    pub obj: Object,
    pub rights: u8,
}

impl Cap {
    pub const fn new(obj: Object, rights: u8) -> Self {
        Self { obj, rights }
    }
}

pub const SLOTS: usize = 16;

pub struct CapTable {
    slots: [Cap; SLOTS],
}

impl CapTable {
    pub const EMPTY: Self = Self { slots: [Cap { obj: Object::Empty, rights: 0 }; SLOTS] };

    pub fn from(caps: &[Cap]) -> Self {
        let mut t = Self::EMPTY;
        t.slots[..caps.len()].copy_from_slice(caps);
        t
    }

    /// Vérifie la poignée `h` et les droits `need`.
    pub fn check(&self, h: u64, need: u8) -> Result<Object, i64> {
        let c = self.slots.get(h as usize).ok_or(E_NOCAP)?;
        if c.obj == Object::Empty {
            return Err(E_NOCAP);
        }
        if c.rights & need != need {
            return Err(E_RIGHTS);
        }
        Ok(c.obj)
    }
}
