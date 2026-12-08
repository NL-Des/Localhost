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

use std::net::SocketAddrV4;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::cgi;
use crate::config::ServerConfig;
use crate::http::chunked::ChunkedDecoder;
use crate::http::request::{self, BodyKind, Request, Version};
use crate::http::response::{FileBody, Response};
use crate::http::router::{self, Handled};
use crate::http::status::Status;
use crate::net::{self, epoll, socket};
use crate::session::Sessions;

/// Taille lue par un `recv`.
const READ_CHUNK: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// On attend la fin des en-têtes (`\r\n\r\n`).
    ReadingHeaders,
    /// Envoi de `HTTP/1.1 100 Continue` avant de lire le corps.
    SendingContinue,
    /// En-têtes reçus et retirés du tampon ; lecture du corps selon `BodyReader`.
    ReadingBody,
    /// Requête complète : on construit la réponse (aucune E/S réseau).
    Processing,
    /// Un script CGI tourne pour cette connexion. On continue d'écouter le
    /// socket : `recv` = 0 signale un client parti (le script est alors tué),
    /// et d'éventuelles requêtes pipelinées sont mises en attente dans le tampon.
    WaitingCgi,
    /// Réponse prête : on l'envoie par morceaux, un `send` par réveil.
    Writing,
}

/// Comment le corps en cours de lecture est délimité.
#[derive(Debug)]
enum BodyReader {
    /// Exactement N octets (`Content-Length`).
    Length(usize),
    /// `Transfer-Encoding: chunked`, décodé au fil de l'eau dans `request.body`.
    Chunked(ChunkedDecoder),
}

/// Une requête commencée doit avoir tous ses en-têtes dans ce délai (sinon 408).
/// Compté depuis le premier octet : un client qui envoie un octet de temps en
/// temps (« slowloris ») ne peut pas garder la connexion indéfiniment.
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
/// Connexion keep-alive (ou neuve) sans aucune requête : fermeture silencieuse.
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
/// Pendant le corps : silence maximal entre deux `recv` (sinon 408).
const BODY_TIMEOUT: Duration = Duration::from_secs(20);
/// Pendant l'envoi : silence maximal entre deux `send` (client qui ne lit plus).
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// Verdict du balayage des timeouts pour une connexion.
#[derive(Debug, PartialEq, Eq)]
pub enum Timeout {
    /// Rien à faire.
    None,
    /// Fermer sans rien envoyer.
    Close,
    /// Une `408 Request Timeout` a été préparée ; elle part puis on ferme.
    Respond,
}

/// Réponse intermédiaire à `Expect: 100-continue`.
const CONTINUE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";

/// Ce que la boucle doit faire après un événement.
#[derive(Debug)]
pub enum Progress {
    /// Garder la connexion (en mettant à jour l'intérêt epoll si besoin).
    Continue,
    /// Fermer la connexion (via `close_connection`).
    Close,
    /// Lancer ce script CGI ; la connexion est passée en `WaitingCgi`.
    StartCgi(Box<cgi::Job>),
}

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

    /// Le socket est lisible : **un seul** `recv`, puis on fait avancer la machine à états.
    /// `sessions` : table partagée par tout le serveur, utilisée si la requête
    /// est complète et routée vers une page de session.
    pub fn on_readable(&mut self, sessions: &mut Sessions) -> Progress {
        let mut buf = [0u8; READ_CHUNK];
        match socket::recv(&self.fd, &mut buf) {
            Ok(0) => Progress::Close, // le client a fermé
            Ok(n) => {
                self.last_activity = Instant::now();
                self.read_buf
                    .extend_from_slice(buf.get(..n).unwrap_or_default());
                self.advance(sessions)
            }
            Err(e) if net::is_transient(&e) => Progress::Continue,
            Err(_) => Progress::Close,
        }
    }

    /// Le socket est inscriptible : **un seul** `send` du reste de la réponse.
    /// Si le morceau courant est parti, on lit d'abord le bloc suivant du fichier.
    pub fn on_writable(&mut self, sessions: &mut Sessions) -> Progress {
        if self.state == State::SendingContinue {
            return self.send_continue(sessions);
        }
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
            Ok(n) => {
                self.write_pos += n;
                self.last_activity = Instant::now();
            }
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
        self.advance(sessions)
    }

    /// Un `send` de `100 Continue` ; une fois parti, on lit le corps.
    fn send_continue(&mut self, sessions: &mut Sessions) -> Progress {
        let pending = self.write_buf.get(self.write_pos..).unwrap_or_default();
        match socket::send(&self.fd, pending) {
            Ok(n) => {
                self.write_pos += n;
                self.last_activity = Instant::now();
            }
            Err(e) if net::is_transient(&e) => return Progress::Continue,
            Err(_) => return Progress::Close,
        }
        if self.write_pos < self.write_buf.len() {
            return Progress::Continue;
        }
        self.write_buf = Vec::new();
        self.write_pos = 0;
        self.state = State::ReadingBody;
        // Une partie du corps est peut-être déjà arrivée.
        self.advance(sessions)
    }

    /// Fait avancer la machine à états avec les octets déjà reçus.
    /// Uniquement du calcul en mémoire : aucune E/S réseau ici.
    fn advance(&mut self, sessions: &mut Sessions) -> Progress {
        loop {
            match self.state {
                State::ReadingHeaders => {
                    if self.started.is_none() && !self.read_buf.is_empty() {
                        self.started = Some(Instant::now());
                    }
                    let Some(end) = find(&self.read_buf, b"\r\n\r\n") else {
                        if let Some(status) = request::oversized_head(&self.read_buf) {
                            return self.fail(status);
                        }
                        return Progress::Continue;
                    };
                    if let Some(status) =
                        request::oversized_head(self.read_buf.get(..end).unwrap_or_default())
                    {
                        return self.fail(status);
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
                    // Taille annoncée ; en chunked elle est inconnue, la limite
                    // est alors vérifiée au fil du décodage.
                    let announced = match body {
                        BodyKind::Length(n) => n,
                        BodyKind::Chunked => 0,
                    };
                    self.keep_alive = request.keep_alive();

                    // Route absente, redirect, 405 ou 413 : réponse sans lire le corps.
                    if let Some(response) = router::precheck(&self.servers, &request, announced) {
                        if body == BodyKind::Length(0) {
                            self.read_buf.drain(..end + 4);
                        } else {
                            // Corps non lu : le flux n'est plus synchronisé, on fermera.
                            self.keep_alive = false;
                            self.read_buf.clear();
                        }
                        self.respond(&request, response);
                        return Progress::Continue;
                    }

                    // En-têtes consommés : le tampon commence au corps.
                    self.read_buf.drain(..end + 4);
                    self.body_reader = match body {
                        BodyKind::Length(n) => BodyReader::Length(n),
                        BodyKind::Chunked => BodyReader::Chunked(ChunkedDecoder::new(
                            router::body_limit(&self.servers, &request),
                        )),
                    };
                    let expects_body = body != BodyKind::Length(0);
                    let wants_continue = expects_continue(&request);
                    self.request = Some(request);

                    // Le client attend `100 Continue` avant d'envoyer le corps
                    // (curl le fait au-delà de 1 Ko) : on le lui donne.
                    if expects_body && wants_continue && self.read_buf.is_empty() {
                        self.write_buf = CONTINUE.to_vec();
                        self.write_pos = 0;
                        self.state = State::SendingContinue;
                        return Progress::Continue;
                    }
                    self.state = State::ReadingBody;
                }
                State::ReadingBody => {
                    let Some(request) = self.request.as_mut() else {
                        return self.fail(Status::INTERNAL_SERVER_ERROR);
                    };
                    match &mut self.body_reader {
                        BodyReader::Length(len) => {
                            let len = *len;
                            if self.read_buf.len() < len {
                                return Progress::Continue;
                            }
                            // Ce qui suit le corps est la requête suivante (pipelining).
                            request.body = self.read_buf.drain(..len).collect();
                        }
                        BodyReader::Chunked(decoder) => {
                            match decoder.feed(&self.read_buf, &mut request.body) {
                                Ok(used) => {
                                    self.read_buf.drain(..used);
                                }
                                Err(status) => return self.fail(status),
                            }
                            if !decoder.is_done() {
                                return Progress::Continue;
                            }
                        }
                    }
                    self.state = State::Processing;
                }
                State::Processing => {
                    let Some(mut request) = self.request.take() else {
                        return self.fail(Status::INTERNAL_SERVER_ERROR);
                    };
                    let client = cgi::Client {
                        local: self.local,
                        peer: self.peer,
                    };
                    match router::handle(&self.servers, &request, sessions, client) {
                        Handled::Response(response) => {
                            self.respond(&request, response);
                            return Progress::Continue;
                        }
                        Handled::Cgi(mut job) => {
                            // Le corps part sur le stdin du script ; la requête
                            // est gardée pour le journal et les pages d'erreur.
                            job.input = std::mem::take(&mut request.body);
                            self.request = Some(request);
                            self.state = State::WaitingCgi;
                            return Progress::StartCgi(Box::new(job));
                        }
                    }
                }
                State::SendingContinue | State::WaitingCgi | State::Writing => {
                    return Progress::Continue;
                }
            }
        }
    }

    /// Appelé par le balayage périodique (une fois par seconde).
    /// Un CGI en cours a son propre délai, géré par la boucle.
    pub fn check_timeout(&mut self, now: Instant) -> Timeout {
        let idle = now.saturating_duration_since(self.last_activity);
        let timed_out = match self.state {
            State::ReadingHeaders => match self.started {
                // Rien reçu depuis la dernière réponse : keep-alive inactif.
                None if idle > IDLE_TIMEOUT => return Timeout::Close,
                None => false,
                Some(t) => now.saturating_duration_since(t) > HEADER_TIMEOUT,
            },
            State::ReadingBody => idle > BODY_TIMEOUT,
            // Le client ne lit pas ce qu'on lui envoie : inutile de lui répondre.
            State::SendingContinue | State::Writing if idle > SEND_TIMEOUT => {
                return Timeout::Close;
            }
            State::SendingContinue | State::Writing | State::Processing | State::WaitingCgi => {
                false
            }
        };
        if !timed_out {
            return Timeout::None;
        }
        // Le délai d'envoi de la 408 repart de maintenant.
        self.last_activity = now;
        self.fail(Status::REQUEST_TIMEOUT);
        Timeout::Respond
    }

    /// Le CGI est terminé (ou a échoué) : on envoie sa réponse.
    pub fn finish_cgi(&mut self, response: Response) {
        if self.state != State::WaitingCgi {
            return;
        }
        match self.request.take() {
            Some(request) => {
                let response = router::finish(&self.servers, &request, response);
                self.respond(&request, response);
            }
            None => self.start_response(response),
        }
    }

    /// Requête invalide : page d'erreur puis fermeture (le flux n'est plus fiable).
    /// Si les en-têtes étaient lus, la page d'erreur est celle du serveur choisi.
    fn fail(&mut self, status: Status) -> Progress {
        self.keep_alive = false;
        self.read_buf.clear();
        match self.request.take() {
            Some(request) => {
                let response = router::error_for(&self.servers, &request, status);
                self.respond(&request, response);
            }
            None => {
                let elapsed = self.elapsed();
                eprintln!(
                    "{} requête refusée -> {} ({elapsed})",
                    self.peer,
                    status.code()
                );
                self.start_response(router::error(&self.servers, status));
            }
        }
        Progress::Continue
    }

    /// Journalise puis prépare l'envoi de la réponse à `request`.
    fn respond(&mut self, request: &Request, response: Response) {
        let elapsed = self.elapsed();
        eprintln!(
            "{} {} {} -> {} ({elapsed})",
            self.peer,
            request.method.as_str(),
            request.target,
            response.status().code()
        );
        let response = if request.method == request::Method::Head {
            response.omit_body()
        } else {
            response
        };
        self.start_response(response);
    }

    /// Durée depuis le premier octet de la requête, pour le journal ; remet
    /// le chronomètre à zéro pour la requête suivante.
    fn elapsed(&mut self) -> String {
        match self.started.take() {
            Some(t) => format!("{:.1} ms", t.elapsed().as_secs_f64() * 1000.0),
            None => "-".to_string(),
        }
    }

    fn start_response(&mut self, response: Response) {
        let (head, file) = response.serialize(self.keep_alive);
        self.write_buf = head;
        self.write_pos = 0;
        self.file = file;
        self.state = State::Writing;
    }
}

/// `Expect: 100-continue` (HTTP/1.1 seulement).
fn expects_continue(request: &Request) -> bool {
    request.version == Version::Http11
        && request
            .header("expect")
            .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
}

/// Position de la première occurrence de `needle` dans `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
