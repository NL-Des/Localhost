//! Construction et sérialisation des réponses.
//!
//! Un corps peut être en mémoire (`Vec<u8>`) ou un fichier : dans ce cas seuls
//! les en-têtes sont sérialisés, et la connexion lit le fichier par blocs de
//! `FILE_CHUNK` entre deux `EPOLLOUT` au lieu de tout charger en mémoire.

mod date;
mod file;
mod serialize;
#[cfg(test)]
mod tests;

use std::fs::File;

use super::status::Status;

pub use date::http_date;
pub use file::FileBody;

pub const SERVER_NAME: &str = "localhost/0.1";

enum Body {
    Bytes(Vec<u8>),
    File { file: File, len: u64 },
}

pub struct Response {
    status: Status,
    headers: Vec<(String, String)>,
    content_type: Option<String>,
    body: Body,
    /// Page d'erreur générée par défaut : remplaçable par une page `error_page`.
    default_page: bool,
    /// Réponse à une requête HEAD : en-têtes seuls (RFC 9110 §9.3.2).
    omit_body: bool,
}

impl Response {
    pub fn new(status: Status) -> Self {
        Self {
            status,
            headers: Vec::new(),
            content_type: None,
            body: Body::Bytes(Vec::new()),
            default_page: false,
            omit_body: false,
        }
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_string(), value.into()));
        self
    }

    /// Corps en mémoire (remplace le corps précédent).
    pub fn body(mut self, bytes: Vec<u8>, content_type: &str) -> Self {
        self.content_type = Some(content_type.to_string());
        self.body = Body::Bytes(bytes);
        self
    }

    /// Corps lu depuis un fichier de `len` octets.
    pub fn file(mut self, file: File, len: u64, content_type: &str) -> Self {
        self.content_type = Some(content_type.to_string());
        self.body = Body::File { file, len };
        self
    }

    /// Réponse à HEAD : `Content-Length` annoncé, mais aucun octet de corps.
    pub fn omit_body(mut self) -> Self {
        self.omit_body = true;
        self
    }

    /// Marque la réponse comme page d'erreur par défaut (voir `error_page::customize`).
    pub fn default_page(mut self) -> Self {
        self.default_page = true;
        self
    }

    pub fn is_default_page(&self) -> bool {
        self.default_page
    }
}
