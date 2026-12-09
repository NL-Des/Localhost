//! `Connection` et sa machine à états :
//!
//! ```text
//! ReadingHeaders -> (SendingContinue) -> ReadingBody -> Processing -> (WaitingCgi) -> Writing
//!        ^                                                                                 |
//!        +------------------------------ keep-alive ---------------------------------------+
//! ```
//!
//! (sinon : fermeture). `SendingContinue` n'existe que si le client a envoyé
//! `Expect: 100-continue` : il attend notre feu vert avant d'envoyer le corps.
//!
//! Une `Connection` ne connaît pas epoll : elle fait **une** E/S quand la boucle
//! le lui demande (`on_readable` / `on_writable`) et dit ce qu'elle attend
//! ensuite via `interest()`. C'est la boucle qui met à jour epoll et qui ferme.

mod advance;
mod io;
mod reply;
mod state;
mod timeout;

use std::net::SocketAddrV4;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::rc::Rc;
use std::time::Instant;

use crate::config::ServerConfig;
use crate::http::request::Request;
use crate::http::response::FileBody;
use crate::net::epoll;
use state::BodyReader;

pub use state::{Progress, State, Timeout};

pub struct Connection {
    fd: OwnedFd,
    /// Adresse du listener qui a accepté ce client (`SERVER_PORT` en CGI).
    local: SocketAddrV4,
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
    body_reader: BodyReader,
    keep_alive: bool,
    /// Dernier `recv` ou `send` réussi (ou création de la connexion).
    last_activity: Instant,
    /// Arrivée du premier octet de la requête en cours : délai des en-têtes
    /// et durée affichée dans le journal.
    started: Option<Instant>,
    /// Intérêt actuellement enregistré dans epoll (évite un `epoll_ctl` inutile).
    pub registered: u32,
}

impl Connection {
    pub fn new(
        fd: OwnedFd,
        local: SocketAddrV4,
        peer: SocketAddrV4,
        servers: Rc<Vec<Rc<ServerConfig>>>,
    ) -> Self {
        Self {
            fd,
            local,
            peer,
            servers,
            state: State::ReadingHeaders,
            read_buf: Vec::new(),
            write_buf: Vec::new(),
            write_pos: 0,
            file: None,
            request: None,
            body_reader: BodyReader::Length(0),
            keep_alive: true,
            last_activity: Instant::now(),
            started: None,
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
            State::ReadingHeaders | State::ReadingBody | State::WaitingCgi => epoll::READ,
            State::SendingContinue | State::Writing => epoll::WRITE,
            State::Processing => epoll::NONE,
        }
    }
}
