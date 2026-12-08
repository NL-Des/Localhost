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

use std::time::Instant;

use super::connection::{Connection, Progress};
use super::timeout::Sweeper;
use crate::config::ServerConfig;
use crate::net::{self, epoll, epoll::Epoll, epoll::Event, socket};
use crate::session::{SESSION_TTL, Sessions};

/// Nombre max d'événements traités par `epoll_wait`.
const MAX_EVENTS: usize = 1024;
/// `epoll_wait` se réveille au moins une fois par seconde (balayage des timeouts, étape 8).
const WAIT_TIMEOUT_MS: i32 = 1000;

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
    /// fd d'un pipe CGI -> fd du client propriétaire (rempli à l'étape 7).
    cgi_pipes: HashMap<RawFd, RawFd>,
    /// Sessions de tous les clients (cookie `session_id`).
    sessions: Sessions,
    sweeper: Sweeper,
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
            sessions: Sessions::new(SESSION_TTL),
            sweeper: Sweeper::new(Instant::now()),
        })
    }

    /// Boucle infinie. Ne rend la main que si `epoll_wait` lui-même échoue.
    pub fn run(&mut self) -> io::Result<()> {
        let mut events = Vec::with_capacity(MAX_EVENTS);
        loop {
            self.epoll.wait(&mut events, WAIT_TIMEOUT_MS)?;
            for &event in &events {
                self.dispatch(event);
            }
            self.sweep(Instant::now());
        }
    }

    /// Au plus une fois par seconde : sessions expirées
    /// (étape 8 : connexions et CGI inactifs).
    fn sweep(&mut self, now: Instant) {
        if !self.sweeper.due(now) {
            return;
        }
        let expired = self.sessions.expire(now);
        if expired > 0 {
            eprintln!("{expired} session(s) expirée(s)");
        }
    }

    fn dispatch(&mut self, event: Event) {
        let fd = event.fd;

        if self.listeners.contains_key(&fd) {
            self.accept_one(fd);
            return;
        }
        if self.cgi_pipes.contains_key(&fd) {
            return; // étape 7 : lecture/écriture des pipes CGI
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
        }
    }

    /// Le listener est lisible : **un** `accept`, puis enregistrement du client en lecture.
    fn accept_one(&mut self, listener_fd: RawFd) {
        let Some(listener) = self.listeners.get(&listener_fd) else {
            return;
        };
        let (fd, peer) = match socket::accept(&listener.fd) {
            Ok(accepted) => accepted,
            Err(e) if net::is_transient(&e) => return, // un autre réveil a déjà pris le client
            Err(e) => {
                // ECONNABORTED, EMFILE… : on ne plante pas (étape 8 : gestion d'EMFILE).
                eprintln!("accept sur {} : {e}", listener.addr);
                return;
            }
        };

        let mut conn = Connection::new(fd, peer, Rc::clone(&listener.servers));
        let raw = conn.raw_fd();
        let interest = conn.interest();
        if let Err(e) = self.epoll.add(raw, interest) {
            eprintln!("epoll add {raw} : {e}");
            return; // `conn` est détruit ici : le socket est fermé
        }
        conn.registered = interest;
        self.connections.insert(raw, conn);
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
        // Étape 7 : tuer le script, fermer et désenregistrer ses pipes.
        self.cgi_pipes.retain(|_, owner| *owner != fd);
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
