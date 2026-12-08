//! Boucle principale : `epoll_wait` puis dispatch des événements
//! (listeners, clients, pipes CGI).
//!
//! Un seul `Epoll` pour tout le serveur : un seul point d'attente, donc aucun
//! client ne peut bloquer les autres. Chaque réveil donne lieu à **une** seule
//! opération (accept, recv ou send) sur le fd concerné.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddrV4;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::rc::Rc;

use std::time::{Duration, Instant};

use super::connection::{Connection, Progress, Timeout};
use super::timeout::Sweeper;
use crate::cgi::{self, CgiProcess, output, process};
use crate::config::ServerConfig;
use crate::handlers::error_page;
use crate::http::status::Status;
use crate::net::{self, epoll, epoll::Epoll, epoll::Event, socket};
use crate::session::{SESSION_TTL, Sessions};

/// Nombre max d'événements traités par `epoll_wait`.
const MAX_EVENTS: usize = 1024;
/// `epoll_wait` se réveille au moins une fois par seconde (balayage des timeouts, étape 8).
const WAIT_TIMEOUT_MS: i32 = 1000;
/// Durée maximale d'un script CGI : au-delà, SIGKILL et 504.
const CGI_TIMEOUT: Duration = Duration::from_secs(10);
/// Au-delà, les listeners sont mis en pause jusqu'à ce qu'une connexion se
/// ferme (les clients attendent dans la file `listen` du noyau). Laisse de la
/// marge sous la limite usuelle de 1024 fd pour les pipes CGI et les fichiers.
const MAX_CONNECTIONS: usize = 768;
/// Après un `accept` en échec faute de descripteurs (EMFILE…), délai avant
/// de réessayer. Sans cette pause, le listener resterait prêt et la boucle
/// tournerait à vide (epoll en level-triggered).
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// Un socket d'écoute par couple `host:port`, et les serveurs qui y sont
/// rattachés (virtual hosts, choisis ensuite par l'en-tête `Host`).
struct Listener {
    fd: OwnedFd,
    addr: SocketAddrV4,
    servers: Rc<Vec<Rc<ServerConfig>>>,
}

pub struct EventLoop {
    epoll: Epoll,
    listeners: HashMap<RawFd, Listener>,
    connections: HashMap<RawFd, Connection>,
    /// fd d'un pipe CGI -> fd du client propriétaire.
    cgi_pipes: HashMap<RawFd, RawFd>,
    /// fd du client -> script CGI qui calcule sa réponse.
    cgis: HashMap<RawFd, CgiProcess>,
    /// Scripts tués pas encore récupérés par `waitpid` (évite les zombies).
    orphans: Vec<libc::pid_t>,
    /// Sessions de tous les clients (cookie `session_id`).
    sessions: Sessions,
    sweeper: Sweeper,
    /// `Some(t)` : listeners retirés d'epoll (intérêt vide) ; on les réactive
    /// à partir de `t` s'il y a de nouveau de la place.
    accept_paused: Option<Instant>,
}

impl EventLoop {
    /// Ouvre un listener par couple `host:port`. Un `bind` qui échoue (port
    /// occupé…) est signalé puis ignoré : les autres serveurs continuent (audit
    /// Q31). On n'abandonne que s'il ne reste aucun listener.
    pub fn new(servers: Vec<ServerConfig>) -> io::Result<Self> {
        let epoll = Epoll::new(MAX_EVENTS)?;
        let mut listeners = HashMap::new();

        for (addr, servers) in group_by_address(servers) {
            let fd = match socket::listen_tcp(addr) {
                Ok(fd) => fd,
                Err(e) => {
                    eprintln!("localhost : impossible d'écouter sur {addr} : {e} (ignoré)");
                    continue;
                }
            };
            epoll.add(fd.as_raw_fd(), epoll::READ)?;
            println!("En écoute sur http://{addr}/ ({})", describe(&servers));
            listeners.insert(
                fd.as_raw_fd(),
                Listener {
                    fd,
                    addr,
                    servers: Rc::new(servers),
                },
            );
        }

        if listeners.is_empty() {
            return Err(io::Error::other("aucune adresse n'a pu être ouverte"));
        }
        Ok(Self {
            epoll,
            listeners,
            connections: HashMap::new(),
            cgi_pipes: HashMap::new(),
            cgis: HashMap::new(),
            orphans: Vec::new(),
            sessions: Sessions::new(SESSION_TTL),
            sweeper: Sweeper::new(Instant::now()),
            accept_paused: None,
        })
    }

    /// Tourne jusqu'à SIGINT / SIGTERM, puis arrête proprement. Ne rend la
    /// main plus tôt que si `epoll_wait` lui-même échoue.
    pub fn run(&mut self) -> io::Result<()> {
        let mut events = Vec::with_capacity(MAX_EVENTS);
        while !net::shutdown_requested() {
            // Listeners en pause : on se réveille plus souvent pour les relancer.
            let timeout = match self.accept_paused {
                Some(_) => ACCEPT_RETRY.as_millis() as i32,
                None => WAIT_TIMEOUT_MS,
            };
            self.epoll.wait(&mut events, timeout)?;
            for &event in &events {
                self.dispatch(event);
            }
            let now = Instant::now();
            self.poll_cgis(now);
            self.sweep(now);
            self.resume_accept(now);
        }
        self.shutdown();
        Ok(())
    }

    /// Arrêt propre : scripts CGI tués et récupérés, clients et listeners fermés.
    fn shutdown(&mut self) {
        eprintln!(
            "localhost : arrêt ({} connexion(s), {} CGI en cours)",
            self.connections.len(),
            self.cgis.len()
        );
        let clients: Vec<RawFd> = self.connections.keys().copied().collect();
        for fd in clients {
            self.close_connection(fd); // tue aussi le CGI du client
        }
        for pid in self.orphans.drain(..) {
            process::wait_blocking(pid);
        }
        self.listeners.clear(); // close() des sockets d'écoute
    }

    /// Au plus une fois par seconde : sessions expirées, connexions inactives.
    fn sweep(&mut self, now: Instant) {
        if !self.sweeper.due(now) {
            return;
        }
        let expired = self.sessions.expire(now);
        if expired > 0 {
            eprintln!("{expired} session(s) expirée(s)");
        }

        let fds: Vec<RawFd> = self.connections.keys().copied().collect();
        for fd in fds {
            let Some(conn) = self.connections.get_mut(&fd) else {
                continue;
            };
            match conn.check_timeout(now) {
                Timeout::None => {}
                Timeout::Close => self.close_connection(fd),
                Timeout::Respond => self.update_interest(fd), // 408 puis fermeture
            }
        }
    }

    // -----------------------------------------------------------------------
    // Acceptation : pause quand on manque de place ou de descripteurs
    // -----------------------------------------------------------------------

    /// Retire les listeners d'epoll jusqu'à `until` (au moins).
    fn pause_accept(&mut self, until: Instant) {
        if self.accept_paused.is_none() {
            for &fd in self.listeners.keys() {
                if let Err(e) = self.epoll.modify(fd, epoll::NONE) {
                    eprintln!("epoll mod listener {fd} : {e}");
                }
            }
        }
        self.accept_paused = Some(until);
    }

    /// Réactive les listeners si le délai est passé et qu'il y a de la place.
    fn resume_accept(&mut self, now: Instant) {
        let Some(until) = self.accept_paused else {
            return;
        };
        if now < until || self.connections.len() >= MAX_CONNECTIONS {
            return;
        }
        for &fd in self.listeners.keys() {
            if let Err(e) = self.epoll.modify(fd, epoll::READ) {
                eprintln!("epoll mod listener {fd} : {e}");
            }
        }
        self.accept_paused = None;
    }

    fn dispatch(&mut self, event: Event) {
        let fd = event.fd;

        if self.listeners.contains_key(&fd) {
            self.accept_one(fd);
            return;
        }
        if let Some(&client) = self.cgi_pipes.get(&fd) {
            self.on_cgi_pipe(client, event);
            return;
        }

        let progress = {
            let Some(conn) = self.connections.get_mut(&fd) else {
                return; // fd inconnu (déjà fermé) : rien à faire
            };
            if event.failed {
                Progress::Close
            } else if event.writable {
                conn.on_writable(&mut self.sessions)
            } else if event.readable {
                conn.on_readable(&mut self.sessions)
            } else {
                Progress::Continue
            }
        };

        match progress {
            Progress::Continue => self.update_interest(fd),
            Progress::Close => self.close_connection(fd),
            Progress::StartCgi(job) => self.start_cgi(fd, *job),
        }
    }

    // -----------------------------------------------------------------------
    // CGI
    // -----------------------------------------------------------------------

    /// Lance le script et enregistre ses pipes dans epoll (stdin en écriture
    /// s'il y a un corps à transmettre, stdout en lecture).
    fn start_cgi(&mut self, client: RawFd, job: cgi::Job) {
        let name = job.name.clone();
        let process = match cgi::spawn(job) {
            Ok(process) => process,
            Err(e) => {
                eprintln!("cgi {name} : lancement impossible : {e}");
                self.answer_cgi(client, error_page::response(Status::INTERNAL_SERVER_ERROR));
                return;
            }
        };
        let pipes = [
            (process.stdin_fd(), epoll::WRITE),
            (process.stdout_fd(), epoll::READ),
        ];
        self.cgis.insert(client, process);
        for (pipe, interest) in pipes {
            let Some(pipe) = pipe else { continue };
            if let Err(e) = self.epoll.add(pipe, interest) {
                eprintln!("cgi {name} : epoll add {pipe} : {e}");
                self.abort_cgi(client);
                self.answer_cgi(client, error_page::response(Status::INTERNAL_SERVER_ERROR));
                return;
            }
            self.cgi_pipes.insert(pipe, client);
        }
        self.update_interest(client);
    }

    /// Un pipe CGI est prêt : **une** écriture (stdin) ou **une** lecture (stdout).
    fn on_cgi_pipe(&mut self, client: RawFd, event: Event) {
        let Some(process) = self.cgis.get_mut(&client) else {
            self.cgi_pipes.remove(&event.fd);
            return;
        };
        if process.stdin_fd() == Some(event.fd) {
            // EPOLLERR sur stdin : le script a fermé son entrée.
            let done = event.failed || !matches!(process.write_input(), Ok(false));
            if done {
                self.release_pipe(event.fd);
                if let Some(process) = self.cgis.get_mut(&client) {
                    process.close_stdin();
                }
            }
        } else if process.stdout_fd() == Some(event.fd) {
            // EPOLLHUP sur stdout : le script a fermé, mais des données peuvent rester.
            match process.read_output() {
                Ok(false) => return,
                Ok(true) => {
                    self.release_pipe(event.fd);
                    if let Some(process) = self.cgis.get_mut(&client) {
                        process.close_stdout();
                    }
                }
                Err(e) => {
                    eprintln!("cgi {} : lecture : {e}", process.name);
                    self.abort_cgi(client);
                    self.answer_cgi(client, error_page::response(Status::INTERNAL_SERVER_ERROR));
                    return;
                }
            }
        }
        self.try_finish_cgi(client);
    }

    /// Si le script a fermé sa sortie et s'est terminé, construit la réponse.
    fn try_finish_cgi(&mut self, client: RawFd) {
        let Some(process) = self.cgis.get_mut(&client) else {
            return;
        };
        let Some(exit) = process.finished() else {
            return;
        };
        let name = process.name.clone();
        let out = process.take_output();
        self.abort_cgi(client); // déjà terminé : ne fait que libérer stdin s'il restait ouvert

        let response = if exit.success() {
            output::to_response(&out).unwrap_or_else(|e| {
                eprintln!("cgi {name} : sortie invalide : {e}");
                error_page::response(Status::INTERNAL_SERVER_ERROR)
            })
        } else {
            eprintln!("cgi {name} : {exit}");
            error_page::response(Status::INTERNAL_SERVER_ERROR)
        };
        self.answer_cgi(client, response);
    }

    /// À chaque tour de boucle : `waitpid(WNOHANG)` des scripts en cours et
    /// des scripts tués (pas de zombie), et timeout des scripts trop longs.
    fn poll_cgis(&mut self, now: Instant) {
        self.orphans
            .retain(|&pid| process::wait_nohang(pid).is_none());
        if self.cgis.is_empty() {
            return;
        }
        let clients: Vec<RawFd> = self.cgis.keys().copied().collect();
        for client in clients {
            let Some(process) = self.cgis.get_mut(&client) else {
                continue;
            };
            process.try_wait();
            if process.elapsed(now) > CGI_TIMEOUT {
                eprintln!(
                    "cgi {} : délai de {} s dépassé, script tué",
                    process.name,
                    CGI_TIMEOUT.as_secs()
                );
                self.abort_cgi(client);
                self.answer_cgi(client, error_page::response(Status::GATEWAY_TIMEOUT));
            } else {
                self.try_finish_cgi(client);
            }
        }
    }

    /// Retire un pipe d'epoll et de la table (avant sa fermeture).
    fn release_pipe(&mut self, pipe: RawFd) {
        if let Err(e) = self.epoll.delete(pipe) {
            eprintln!("epoll del {pipe} : {e}");
        }
        self.cgi_pipes.remove(&pipe);
    }

    /// Désenregistre les pipes du script de `client`, les ferme et tue le
    /// script s'il tourne encore (il sera récupéré plus tard par `waitpid`).
    fn abort_cgi(&mut self, client: RawFd) {
        let Some(process) = self.cgis.remove(&client) else {
            return;
        };
        for pipe in [process.stdin_fd(), process.stdout_fd()]
            .into_iter()
            .flatten()
        {
            self.release_pipe(pipe);
        }
        if let Some(pid) = process.kill() {
            self.orphans.push(pid);
        }
    }

    /// Envoie la réponse du CGI au client.
    fn answer_cgi(&mut self, client: RawFd, response: crate::http::response::Response) {
        if let Some(conn) = self.connections.get_mut(&client) {
            conn.finish_cgi(response);
        }
        self.update_interest(client);
    }

    /// Le listener est lisible : **un** `accept`, puis enregistrement du client en lecture.
    fn accept_one(&mut self, listener_fd: RawFd) {
        let Some(listener) = self.listeners.get(&listener_fd) else {
            return;
        };
        let (fd, peer) = match socket::accept(&listener.fd) {
            Ok(accepted) => accepted,
            Err(e) if net::is_transient(&e) => return, // un autre réveil a déjà pris le client
            Err(e) if net::is_resource_exhausted(&e) => {
                // EMFILE… : le client reste dans la file du noyau ; on réessaie plus tard.
                eprintln!("accept sur {} : {e} (nouvel essai dans {ACCEPT_RETRY:?})", listener.addr);
                self.pause_accept(Instant::now() + ACCEPT_RETRY);
                return;
            }
            Err(e) => {
                // ECONNABORTED… : ce client-là est perdu, les autres continuent.
                eprintln!("accept sur {} : {e}", listener.addr);
                return;
            }
        };

        let mut conn = Connection::new(fd, listener.addr, peer, Rc::clone(&listener.servers));
        let raw = conn.raw_fd();
        let interest = conn.interest();
        if let Err(e) = self.epoll.add(raw, interest) {
            eprintln!("epoll add {raw} : {e}");
            return; // `conn` est détruit ici : le socket est fermé
        }
        conn.registered = interest;
        self.connections.insert(raw, conn);
        if self.connections.len() >= MAX_CONNECTIONS {
            eprintln!("{MAX_CONNECTIONS} connexions ouvertes : nouvelles connexions en attente");
            self.pause_accept(Instant::now());
        }
    }

    /// Met à jour l'intérêt epoll si l'état de la connexion l'a changé.
    fn update_interest(&mut self, fd: RawFd) {
        let Some(conn) = self.connections.get_mut(&fd) else {
            return;
        };
        let wanted = conn.interest();
        if wanted == conn.registered {
            return;
        }
        match self.epoll.modify(fd, wanted) {
            Ok(()) => conn.registered = wanted,
            Err(e) => {
                eprintln!("epoll mod {fd} : {e}");
                self.close_connection(fd);
            }
        }
    }

    /// **Seul** chemin de fermeture d'un client : retrait d'epoll, nettoyage du
    /// CGI associé, retrait de la table, puis `close` (Drop de l'`OwnedFd`).
    fn close_connection(&mut self, fd: RawFd) {
        let Some(conn) = self.connections.remove(&fd) else {
            return;
        };
        if let Err(e) = self.epoll.delete(fd) {
            eprintln!("epoll del {fd} : {e}");
        }
        // Client parti pendant un CGI : le script est tué, ses pipes fermés.
        self.abort_cgi(fd);
        drop(conn); // close(fd)
    }
}

/// Regroupe les serveurs par `host:port`, dans l'ordre de déclaration : pour
/// chaque adresse, le premier serveur est celui par défaut.
fn group_by_address(servers: Vec<ServerConfig>) -> Vec<(SocketAddrV4, Vec<Rc<ServerConfig>>)> {
    let mut groups: Vec<(SocketAddrV4, Vec<Rc<ServerConfig>>)> = Vec::new();
    for server in servers.into_iter().map(Rc::new) {
        for &port in &server.ports {
            let addr = SocketAddrV4::new(server.host, port);
            match groups.iter_mut().find(|(a, _)| *a == addr) {
                Some((_, group)) => group.push(Rc::clone(&server)),
                None => groups.push((addr, vec![Rc::clone(&server)])),
            }
        }
    }
    groups
}

/// `server #1 [a.local], server #2` : pour le message de démarrage.
fn describe(servers: &[Rc<ServerConfig>]) -> String {
    let parts: Vec<String> = servers
        .iter()
        .map(|s| {
            if s.server_names.is_empty() {
                format!("server #{}", s.number)
            } else {
                format!("server #{} {}", s.number, s.server_names.join(" "))
            }
        })
        .collect();
    parts.join(", ")
}
