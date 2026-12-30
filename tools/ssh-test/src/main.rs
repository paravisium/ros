use ros_user::cmd::Action;
use ros_user::ssh::{self, Config, Io, Shell, Tampons};
use std::io::{Read, Write as IoWrite};
use std::net::{TcpListener, TcpStream};

struct Flux(TcpStream);
impl Io for Flux {
    fn recv(&mut self, b: &mut [u8]) -> usize {
        self.0.read(b).unwrap_or(0)
    }
    fn send(&mut self, d: &[u8]) -> bool {
        self.0.write_all(d).is_ok()
    }
}

struct Coquille;
impl Shell for Coquille {
    fn exec(&mut self, l: &str, out: &mut dyn core::fmt::Write) -> Action {
        match l {
            "quitter" => Action::Quit,
            "redemarrer" => Action::Reboot,
            _ => {
                let _ = writeln!(out, "(banc d'essai) commande reçue : « {} »", l);
                Action::Continue
            }
        }
    }
    fn journal(&mut self, m: &str) {
        eprintln!("{m}");
    }
}

fn alea() -> u64 {
    let mut b = [0u8; 8];
    std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut b).unwrap();
    u64::from_le_bytes(b)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cle = std::fs::read_to_string(&args[1]).expect("authorized_keys");
    let cles: Vec<[u8; 32]> = cle.lines().filter_map(ssh::lire_authorized_key).collect();
    eprintln!("{} clé(s) autorisée(s)", cles.len());
    let ecoute = TcpListener::bind("127.0.0.1:2222").unwrap();
    let mut t: Box<Tampons> = unsafe { Box::new_zeroed().assume_init() };
    let cfg = Config { graine_hote: [7u8; 32], cles_autorisees: &cles, alea };
    for c in ecoute.incoming().take(3) {
        let mut f = Flux(c.unwrap());
        match ssh::session(&mut f, &mut t, &cfg, &mut Coquille) {
            Ok(_) => eprintln!("session terminée normalement"),
            Err(e) => eprintln!("session : erreur {e}"),
        }
    }
}
