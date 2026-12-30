//! Interprétation de la barre d’adresse avant toute requête réseau.

use alloc::{format, string::String};
use core::fmt::Write;

pub fn destination(saisie: &str, limite: usize) -> Option<String> {
    let texte = saisie.trim();
    if texte.is_empty() {
        return None;
    }
    let (schema, reste) = texte.split_once("://").unwrap_or(("", texte));
    let hote = reste.split(['/', '?', '#']).next()?;
    let adresse = if !schema.is_empty() || (!texte.contains(char::is_whitespace)
        && (hote.contains(['.', ':']) || hote == "localhost" || reste.contains('/')))
    {
        if texte.contains(char::is_whitespace) || texte.chars().any(char::is_control)
            || !["", "http", "https"].contains(&schema) || hote.is_empty()
        {
            return None;
        }
        let schema = if schema.is_empty() { "https" } else { schema };
        let chemin = &reste[hote.len()..];
        let barre = if chemin.starts_with(['?', '#']) { "/" } else { "" };
        format!("{schema}://{hote}{barre}{chemin}")
    } else {
        let mut url = String::from("https://lite.duckduckgo.com/lite/?q=");
        for b in texte.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                url.push(char::from(b));
            } else {
                let _ = write!(url, "%{b:02X}");
            }
        }
        url
    };
    (adresse.len() <= limite).then_some(adresse)
}

#[cfg(test)]
mod tests {
    use super::destination;

    #[test]
    fn recherche_encodee() {
        assert_eq!(destination("  café & thé #1  ", 512).as_deref(),
            Some("https://lite.duckduckgo.com/lite/?q=caf%C3%A9%20%26%20th%C3%A9%20%231"));
        assert!(destination("été", 16).is_none());
        assert!(destination("   ", 512).is_none());
    }

    #[test]
    fn adresses_http_et_https() {
        assert_eq!(destination("example.org?q=ros", 512).as_deref(), Some("https://example.org/?q=ros"));
        assert_eq!(destination("http://192.168.1.2:8080/page", 512).as_deref(), Some("http://192.168.1.2:8080/page"));
        assert!(destination("ftp://example.org/file", 512).is_none());
        assert!(destination("https://exemple.org/avec espace", 512).is_none());
    }
}
