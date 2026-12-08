//! `Connection` et sa machine à états :
//!
//! ```text
//! ReadingHeaders -> ReadingBody -> Processing -> (WaitingCgi) -> Writing
//!        ^                                                          |
//!        +------------------- keep-alive ---------------------------+   sinon : fermeture
//! ```
//!
//! Une `Connection` ne connaît pas epoll : elle fait **une** E/S quand la boucle
//! le lui demande (`on_readable` / `on_writable`) et dit ce qu'elle attend
//! ensuite via `interest()`. C'est la boucle qui met à jour epoll et qui ferme.

use std::net::SocketAddrV4;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};

use crate::net::{self, epoll, socket};

/// Taille lue par un `recv`.
const READ_CHUNK: usize = 16 * 1024;
/// Au-delà, des en-têtes sans `\r\n\r\n` sont refusés (étape 3 : réponse 431).
const MAX_HEADER_SIZE: usize = 8 * 1024;
/// Limite provisoire du corps (étape 4-5 : `client_body_size` + réponse 413).
const MAX_BODY_SIZE: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// On attend la fin des en-têtes (`\r\n\r\n`).
    ReadingHeaders,
    /// En-têtes reçus ; on attend `body_len` octets à partir de `body_start`.
    ReadingBody { body_start: usize, body_len: usize },
    /// Requête complète : on construit la réponse (aucune E/S réseau).
    Processing,
    /// Un script CGI tourne pour cette connexion.
    #[allow(dead_code)] // utilisé à l'étape 7
    WaitingCgi,
    /// Réponse prête : on l'envoie par morceaux, un `send` par réveil.
    Writing,
}

/// Ce que la boucle doit faire après un événement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// Garder la connexion (en mettant à jour l'intérêt epoll si besoin).
    Continue,
    /// Fermer la connexion (via `close_connection`).
    Close,
}

/// En-tête minimal extrait de la requête. Provisoire : remplacé par le vrai
/// parseur (`http/request.rs`) à l'étape 3.
#[derive(Debug)]
struct Head {
    request_line: String,
    keep_alive: bool,
}

pub struct Connection {
    fd: OwnedFd,
    peer: SocketAddrV4,
    local: SocketAddrV4,
    state: State,
    /// Octets reçus et pas encore consommés (peut contenir la requête suivante : pipelining).
    read_buf: Vec<u8>,
    /// Réponse en cours d'envoi, et ce qui en a déjà été envoyé.
    write_buf: Vec<u8>,
    write_pos: usize,
    /// Requête en cours (connue dès la fin des en-têtes).
    head: Option<Head>,
    keep_alive: bool,
    /// Intérêt actuellement enregistré dans epoll (évite un `epoll_ctl` inutile).
    pub registered: u32,
}

impl Connection {
    pub fn new(fd: OwnedFd, peer: SocketAddrV4, local: SocketAddrV4) -> Self {
        Self {
            fd,
            peer,
            local,
            state: State::ReadingHeaders,
            read_buf: Vec::new(),
            write_buf: Vec::new(),
            write_pos: 0,
            head: None,
            keep_alive: true,
            registered: epoll::NONE,
        }
    }

    pub fn raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    /// Intérêt epoll voulu dans l'état actuel. `EPOLLOUT` seulement quand une
    /// réponse est prête : sinon epoll réveillerait la boucle en permanence.
    pub fn interest(&self) -> u32 {
        match self.state {
            State::ReadingHeaders | State::ReadingBody { .. } => epoll::READ,
            State::Writing => epoll::WRITE,
            State::Processing | State::WaitingCgi => epoll::NONE,
        }
    }

    /// Le socket est lisible : **un seul** `recv`, puis on fait avancer la machine à états.
    pub fn on_readable(&mut self) -> Progress {
        let mut buf = [0u8; READ_CHUNK];
        match socket::recv(&self.fd, &mut buf) {
            Ok(0) => Progress::Close, // le client a fermé
            Ok(n) => {
                self.read_buf.extend_from_slice(buf.get(..n).unwrap_or_default());
                self.advance()
            }
            Err(e) if net::is_transient(&e) => Progress::Continue,
            Err(_) => Progress::Close,
        }
    }

    /// Le socket est inscriptible : **un seul** `send` du reste de la réponse.
    pub fn on_writable(&mut self) -> Progress {
        if self.state != State::Writing {
            return Progress::Continue;
        }
        let pending = self.write_buf.get(self.write_pos..).unwrap_or_default();
        match socket::send(&self.fd, pending) {
            Ok(n) => self.write_pos += n,
            Err(e) if net::is_transient(&e) => return Progress::Continue,
            Err(_) => return Progress::Close,
        }
        if self.write_pos < self.write_buf.len() {
            return Progress::Continue; // le reste au prochain EPOLLOUT
        }

        // Réponse entièrement envoyée.
        if !self.keep_alive {
            return Progress::Close;
        }
        self.write_buf.clear();
        self.write_pos = 0;
        self.state = State::ReadingHeaders;
        // Le tampon contient peut-être déjà la requête suivante (pipelining) :
        // aucun nouvel EPOLLIN n'arrivera pour elle, on la traite tout de suite.
        self.advance()
    }

    /// Fait avancer la machine à états avec les octets déjà reçus.
    /// Uniquement du calcul en mémoire : aucune E/S réseau ici.
    fn advance(&mut self) -> Progress {
        loop {
            match self.state {
                State::ReadingHeaders => {
                    let Some(end) = find(&self.read_buf, b"\r\n\r\n") else {
                        if self.read_buf.len() > MAX_HEADER_SIZE {
                            return Progress::Close; // étape 3 : 431
                        }
                        return Progress::Continue;
                    };
                    let body_start = end + 4;
                    let Some((head, body_len)) =
                        self.read_buf.get(..end).and_then(parse_head)
                    else {
                        return Progress::Close; // étape 3 : 400
                    };
                    if body_len > MAX_BODY_SIZE {
                        return Progress::Close; // étape 5 : 413
                    }
                    self.keep_alive = head.keep_alive;
                    self.head = Some(head);
                    self.state = State::ReadingBody {
                        body_start,
                        body_len,
                    };
                }
                State::ReadingBody {
                    body_start,
                    body_len,
                } => {
                    let request_end = body_start + body_len;
                    if self.read_buf.len() < request_end {
                        return Progress::Continue;
                    }
                    // On retire la requête du tampon ; ce qui suit est la requête suivante.
                    self.read_buf.drain(..request_end);
                    self.state = State::Processing;
                }
                State::Processing => {
                    self.build_response();
                    self.state = State::Writing;
                    return Progress::Continue;
                }
                State::WaitingCgi | State::Writing => return Progress::Continue,
            }
        }
    }

    /// Provisoire : répond « Hello » à toute requête (étape 3 : vrais handlers).
    fn build_response(&mut self) {
        if let Some(head) = self.head.take() {
            eprintln!("{} -> {} : {}", self.peer, self.local, head.request_line);
        }
        let body = "Hello\n";
        let connection = if self.keep_alive { "keep-alive" } else { "close" };
        let response = format!(
            "HTTP/1.1 200 OK\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\
             Content-Length: {}\r\n\
             Connection: {connection}\r\n\
             \r\n\
             {body}",
            body.len()
        );
        self.write_buf = response.into_bytes();
        self.write_pos = 0;
    }
}

/// Position de la première occurrence de `needle` dans `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Lecture minimale des en-têtes : ligne de requête, `Connection`, `Content-Length`.
/// Provisoire, remplacé par `http/request.rs` à l'étape 3.
fn parse_head(raw: &[u8]) -> Option<(Head, usize)> {
    let text = std::str::from_utf8(raw).ok()?;
    let mut lines = text.split("\r\n");
    let request_line = lines.next()?.to_string();
    // HTTP/1.1 : keep-alive par défaut ; HTTP/1.0 : fermeture par défaut.
    let mut keep_alive = !request_line.ends_with("HTTP/1.0");
    let mut content_length = 0;

    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            content_length = value.parse().ok()?;
        } else if name.eq_ignore_ascii_case("connection") {
            if value.eq_ignore_ascii_case("close") {
                keep_alive = false;
            } else if value.eq_ignore_ascii_case("keep-alive") {
                keep_alive = true;
            }
        }
    }
    Some((
        Head {
            request_line,
            keep_alive,
        },
        content_length,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_head_defaults() {
        let (head, len) = parse_head(b"GET / HTTP/1.1\r\nHost: a").unwrap();
        assert!(head.keep_alive);
        assert_eq!(len, 0);
        let (head, _) = parse_head(b"GET / HTTP/1.0\r\nHost: a").unwrap();
        assert!(!head.keep_alive);
    }

    #[test]
    fn parse_head_headers() {
        let (head, len) =
            parse_head(b"POST / HTTP/1.1\r\ncontent-LENGTH: 12\r\nConnection: Close").unwrap();
        assert!(!head.keep_alive);
        assert_eq!(len, 12);
        assert!(parse_head(b"POST / HTTP/1.1\r\nContent-Length: abc").is_none());
    }
}
