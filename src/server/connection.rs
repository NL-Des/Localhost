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
use std::rc::Rc;

use crate::config::ServerConfig;
use crate::http::request::{self, BodyKind, Request};
use crate::http::response::{FileBody, Response};
use crate::http::router;
use crate::http::status::Status;
use crate::net::{self, epoll, socket};

/// Taille lue par un `recv`.
const READ_CHUNK: usize = 16 * 1024;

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

pub struct Connection {
    fd: OwnedFd,
    peer: SocketAddrV4,
    /// Serveurs rattachés au listener qui a accepté ce client (virtual hosts).
    /// Le premier est le serveur par défaut.
    servers: Rc<Vec<Rc<ServerConfig>>>,
    state: State,
    /// Octets reçus et pas encore consommés (peut contenir la requête suivante : pipelining).
    read_buf: Vec<u8>,
    /// Morceau de réponse en cours d'envoi, et ce qui en a déjà été envoyé.
    write_buf: Vec<u8>,
    write_pos: usize,
    /// Fichier dont la suite est lue par blocs une fois `write_buf` vidé.
    file: Option<FileBody>,
    /// Requête en cours (connue dès la fin des en-têtes).
    request: Option<Request>,
    keep_alive: bool,
    /// Intérêt actuellement enregistré dans epoll (évite un `epoll_ctl` inutile).
    pub registered: u32,
}

impl Connection {
    pub fn new(fd: OwnedFd, peer: SocketAddrV4, servers: Rc<Vec<Rc<ServerConfig>>>) -> Self {
        Self {
            fd,
            peer,
            servers,
            state: State::ReadingHeaders,
            read_buf: Vec::new(),
            write_buf: Vec::new(),
            write_pos: 0,
            file: None,
            request: None,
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
                self.read_buf
                    .extend_from_slice(buf.get(..n).unwrap_or_default());
                self.advance()
            }
            Err(e) if net::is_transient(&e) => Progress::Continue,
            Err(_) => Progress::Close,
        }
    }

    /// Le socket est inscriptible : **un seul** `send` du reste de la réponse.
    /// Si le morceau courant est parti, on lit d'abord le bloc suivant du fichier.
    pub fn on_writable(&mut self) -> Progress {
        if self.state != State::Writing {
            return Progress::Continue;
        }
        if self.write_pos >= self.write_buf.len()
            && let Some(file) = &mut self.file
        {
            if let Err(e) = file.fill(&mut self.write_buf) {
                // Les en-têtes sont partis : on ne peut plus répondre autre chose.
                eprintln!("{} : lecture du fichier : {e}", self.peer);
                return Progress::Close;
            }
            self.write_pos = 0;
            if file.is_done() {
                self.file = None;
            }
        }

        let pending = self.write_buf.get(self.write_pos..).unwrap_or_default();
        match socket::send(&self.fd, pending) {
            Ok(n) => self.write_pos += n,
            Err(e) if net::is_transient(&e) => return Progress::Continue,
            Err(_) => return Progress::Close,
        }
        if self.write_pos < self.write_buf.len() || self.file.is_some() {
            return Progress::Continue; // la suite au prochain EPOLLOUT
        }

        // Réponse entièrement envoyée.
        if !self.keep_alive {
            return Progress::Close;
        }
        self.write_buf = Vec::new();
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
                        if self.read_buf.len() > request::MAX_HEADER_SIZE {
                            return self.fail(Status::HEADER_FIELDS_TOO_LARGE);
                        }
                        return Progress::Continue;
                    };
                    if end > request::MAX_HEADER_SIZE {
                        return self.fail(Status::HEADER_FIELDS_TOO_LARGE);
                    }
                    let parsed = self
                        .read_buf
                        .get(..end)
                        .ok_or(Status::BAD_REQUEST)
                        .and_then(request::parse_head);
                    let (request, body) = match parsed {
                        Ok(parsed) => parsed,
                        Err(status) => return self.fail(status),
                    };
                    let body_len = match body {
                        BodyKind::Length(n) => n,
                        // Étape 5 : décodeur chunked.
                        BodyKind::Chunked => return self.fail(Status::NOT_IMPLEMENTED),
                    };
                    self.keep_alive = request.keep_alive();

                    // Route absente, redirect, 405 ou 413 : réponse sans lire le corps.
                    if let Some(response) = router::precheck(&self.servers, &request, body_len) {
                        if body_len == 0 {
                            self.read_buf.drain(..end + 4);
                        } else {
                            // Corps non lu : le flux n'est plus synchronisé, on fermera.
                            self.keep_alive = false;
                            self.read_buf.clear();
                        }
                        self.respond(&request, response);
                        return Progress::Continue;
                    }
                    self.request = Some(request);
                    self.state = State::ReadingBody {
                        body_start: end + 4,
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
                    if let Some(request) = &mut self.request {
                        request.body = self
                            .read_buf
                            .get(body_start..request_end)
                            .unwrap_or_default()
                            .to_vec();
                    }
                    // On retire la requête du tampon ; ce qui suit est la requête suivante.
                    self.read_buf.drain(..request_end);
                    self.state = State::Processing;
                }
                State::Processing => {
                    let Some(request) = self.request.take() else {
                        return self.fail(Status::INTERNAL_SERVER_ERROR);
                    };
                    let response = router::handle(&self.servers, &request);
                    self.respond(&request, response);
                    return Progress::Continue;
                }
                State::WaitingCgi | State::Writing => return Progress::Continue,
            }
        }
    }

    /// Requête invalide : page d'erreur puis fermeture (le flux n'est plus fiable).
    fn fail(&mut self, status: Status) -> Progress {
        eprintln!("{} requête refusée -> {}", self.peer, status.code());
        self.keep_alive = false;
        self.request = None;
        self.read_buf.clear();
        self.start_response(router::error(&self.servers, status));
        Progress::Continue
    }

    /// Journalise puis prépare l'envoi de la réponse à `request`.
    fn respond(&mut self, request: &Request, response: Response) {
        eprintln!(
            "{} \"{} {}\" -> {}",
            self.peer,
            request.method.as_str(),
            request.target,
            response.status().code()
        );
        self.start_response(response);
    }

    fn start_response(&mut self, response: Response) {
        let (head, file) = response.serialize(self.keep_alive);
        self.write_buf = head;
        self.write_pos = 0;
        self.file = file;
        self.state = State::Writing;
    }
}

/// Position de la première occurrence de `needle` dans `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
