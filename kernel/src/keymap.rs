//! Disposition AZERTY française pour les codes d'usage HID (page clavier).
//!
//! `mods` : octet de modificateurs du rapport boot (bit 1/5 = Maj, bit 6 = AltGr).

/// Touches spéciales, transmises comme caractères d'usage privé Unicode.
pub const HAUT: char = '\u{E001}';
pub const BAS: char = '\u{E002}';
pub const PAGE_HAUT: char = '\u{E003}';
pub const PAGE_BAS: char = '\u{E004}';
pub const GAUCHE: char = '\u{E005}';
pub const DROITE: char = '\u{E006}';
pub const ORIGINE: char = '\u{E007}';
pub const FIN: char = '\u{E008}';

pub fn azerty(code: u8, mods: u8) -> Option<char> {
    match code {
        0x52 => return Some(HAUT),
        0x51 => return Some(BAS),
        0x4B => return Some(PAGE_HAUT),
        0x4E => return Some(PAGE_BAS),
        0x50 => return Some(GAUCHE),
        0x4F => return Some(DROITE),
        0x4A => return Some(ORIGINE),
        0x4D => return Some(FIN),
        _ => {}
    }
    let shift = mods & 0x22 != 0;
    let altgr = mods & 0x40 != 0;
    let ctrl = mods & 0x11 != 0;

    if altgr {
        return match code {
            0x1F => Some('~'),
            0x20 => Some('#'),
            0x21 => Some('{'),
            0x22 => Some('['),
            0x23 => Some('|'),
            0x24 => Some('`'),
            0x25 => Some('\\'),
            0x26 => Some('^'),
            0x27 => Some('@'),
            0x2D => Some(']'),
            0x2E => Some('}'),
            0x08 => Some('€'),
            _ => None,
        };
    }

    // Lettres : positions US → AZERTY (A↔Q, Z↔W, M à la place de ;).
    if (0x04..=0x1D).contains(&code) {
        let us = (b'a' + code - 0x04) as char;
        let c = match us {
            'a' => 'q',
            'q' => 'a',
            'z' => 'w',
            'w' => 'z',
            'm' => {
                let c = if shift { '?' } else { ',' };
                return Some(c);
            }
            c => c,
        };
        let c = if shift { c.to_ascii_uppercase() } else { c };
        return Some(if ctrl { ((c.to_ascii_lowercase() as u8) - b'a' + 1) as char } else { c });
    }

    let (normal, shifted) = match code {
        0x1E => ('&', '1'),
        0x1F => ('é', '2'),
        0x20 => ('"', '3'),
        0x21 => ('\'', '4'),
        0x22 => ('(', '5'),
        0x23 => ('-', '6'),
        0x24 => ('è', '7'),
        0x25 => ('_', '8'),
        0x26 => ('ç', '9'),
        0x27 => ('à', '0'),
        0x28 => ('\n', '\n'),
        0x29 => ('\x1b', '\x1b'),
        0x2A => ('\x08', '\x08'),
        0x2B => ('\t', '\t'),
        0x2C => (' ', ' '),
        0x2D => (')', '°'),
        0x2E => ('=', '+'),
        0x2F => ('^', '¨'),
        0x30 => ('$', '£'),
        0x31 | 0x32 => ('*', 'µ'),
        0x33 => ('m', 'M'),
        0x34 => ('ù', '%'),
        0x35 => ('²', '²'),
        0x36 => (';', '.'),
        0x37 => (':', '/'),
        0x38 => ('!', '§'),
        0x64 => ('<', '>'),
        _ => return None,
    };
    let c = if shift { shifted } else { normal };
    if ctrl && c.is_ascii_alphabetic() {
        Some(((c.to_ascii_lowercase() as u8) - b'a' + 1) as char)
    } else {
        Some(c)
    }
}
