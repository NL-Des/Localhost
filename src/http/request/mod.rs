//! Parseur HTTP : ligne de requête et en-têtes.
//!
//! Le parseur est appelé par `Connection` une fois `\r\n\r\n` reçu ; il ne lit
//! rien lui-même. Le corps est ensuite accumulé par la connexion selon
//! `BodyKind`. Toute erreur renvoie le statut à répondre (la connexion est
//! ensuite fermée).

mod body;
mod method;
mod parse;
#[cfg(test)]
mod tests;
mod uri;

use super::status::Status;

pub use method::Method;
pub use parse::parse_head;
pub use uri::normalize;

/// Au-delà, des en-têtes sans `\r\n\r\n` sont refusés (431).
pub const MAX_HEADER_SIZE: usize = 8 * 1024;
/// Nombre maximal de lignes d'en-tête (431 au-delà).
const MAX_HEADERS: usize = 100;
/// Longueur maximale de la cible de la requête (414 au-delà).
pub const MAX_URI_LENGTH: usize = 4096;

/// En-têtes encore incomplets (`buf` sans `\r\n\r\n`) : déjà trop longs ?
/// 414 si c'est la ligne de requête qui déborde (URI géante), sinon 431.
pub fn oversized_head(buf: &[u8]) -> Option<Status> {
    let line_end = super::find(buf, b"\r\n");
    let line_len = line_end.unwrap_or(buf.len());
    // Méthode + espaces + version : quelques dizaines d'octets de marge.
    if line_len > MAX_URI_LENGTH + 32 {
        return Some(Status::URI_TOO_LONG);
    }
    (buf.len() > MAX_HEADER_SIZE).then_some(Status::HEADER_FIELDS_TOO_LARGE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    Http10,
    Http11,
}

/// Comment le corps de la requête est délimité.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyKind {
    /// Exactement N octets (`Content-Length`, 0 s'il est absent).
    Length(usize),
    /// `Transfer-Encoding: chunked` (décodé à l'étape 5).
    Chunked,
}

#[derive(Debug)]
pub struct Request {
    pub method: Method,
    /// Cible brute, telle que reçue (pour le journal).
    pub target: String,
    /// Partie chemin de la cible, **non décodée** (pour les redirections).
    pub raw_path: String,
    /// Chemin décodé (`%XX`) et normalisé (`.`, `..`, `//`) ; commence par `/`.
    pub path: String,
    /// Ce qui suit `?`, brut (sans le `?`).
    pub query: String,
    pub version: Version,
    /// En-têtes dans l'ordre reçu ; noms en minuscules, valeurs trimées.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// Valeur du premier en-tête `name` (en minuscules).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers_all(name).next()
    }

    fn headers_all<'a, 'n>(&'a self, name: &'n str) -> impl Iterator<Item = &'a str> + use<'a, 'n> {
        self.headers
            .iter()
            .filter(move |(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// HTTP/1.1 : keep-alive sauf `Connection: close`.
    /// HTTP/1.0 : fermeture sauf `Connection: keep-alive`.
    pub fn keep_alive(&self) -> bool {
        let has = |token: &str| {
            self.headers_all("connection")
                .flat_map(|v| v.split(','))
                .any(|t| t.trim().eq_ignore_ascii_case(token))
        };
        match self.version {
            Version::Http11 => !has("close"),
            Version::Http10 => has("keep-alive"),
        }
    }
}
