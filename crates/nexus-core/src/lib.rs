//! Tipos compartidos por todos los crates.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TabId(pub u64);

#[derive(Debug, thiserror::Error)]
pub enum NexusError {
    #[error("URL inválida: {0}")]
    InvalidUrl(String),
    #[error("error de motor: {0}")]
    Engine(String),
    #[error("error de almacenamiento: {0}")]
    Storage(String),
}

pub type Result<T> = std::result::Result<T, NexusError>;

/// Motor de búsqueda por defecto.
pub const SEARCH_URL: &str = "https://duckduckgo.com/";

/// Convierte lo que escribe el usuario en la barra en una URL:
/// una dirección (con o sin `https://`) o una búsqueda.
pub fn normalize_input(input: &str) -> String {
    let s = input.trim();
    if let Ok(u) = url::Url::parse(s) {
        if matches!(u.scheme(), "http" | "https" | "file" | "about" | "data") {
            return u.to_string();
        }
    }
    let looks_like_host = !s.contains(char::is_whitespace)
        && (s.contains('.') || s.starts_with("localhost"))
        && !s.starts_with('.');
    if looks_like_host {
        if let Ok(u) = url::Url::parse(&format!("https://{s}")) {
            return u.to_string();
        }
    }
    let mut u = url::Url::parse(SEARCH_URL).expect("URL de búsqueda válida");
    u.query_pairs_mut().append_pair("q", s);
    u.to_string()
}

#[cfg(test)]
mod tests {
    use super::normalize_input as n;

    #[test]
    fn direcciones_busquedas_y_esquemas() {
        assert_eq!(n("https://rust-lang.org"), "https://rust-lang.org/");
        assert_eq!(n("  github.com  "), "https://github.com/");
        assert_eq!(n("localhost:8080"), "https://localhost:8080/");
        assert_eq!(n("file:///tmp/a.html"), "file:///tmp/a.html");
        assert_eq!(n("hola mundo"), "https://duckduckgo.com/?q=hola+mundo");
        assert!(n("javascript:alert(1)").starts_with("https://duckduckgo.com/?q="));
        assert!(n("rust").starts_with("https://duckduckgo.com/?q=rust"));
    }
}
