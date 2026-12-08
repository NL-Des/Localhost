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

use super::connection::{Connection, Progress};
use crate::config::Route;
use crate::net::{self, epoll, epoll::Epoll, epoll::Event, socket};

/// Nombre max d'événements traités par `epoll_wait`.
const MAX_EVENTS: usize = 1024;
/// `epoll_wait` se réveille au moins une fois par seconde (balayage des timeouts, étape 8).
const WAIT_TIMEOUT_MS: i32 = 1000;

/// Un socket d'écoute. Étape 4 : y rattacher les `ServerConfig` (virtual hosts).
struct Listener {
    fd: OwnedFd,
    addr: SocketAddrV4,
}

pub struct EventLoop {
    epoll: Epoll,
    listeners: HashMap<RawFd, Listener>,
    connections: HashMap<RawFd, Connection>,
    /// fd d'un pipe CGI -> fd du client propriétaire (rempli à l'étape 7).
    cgi_pipes: HashMap<RawFd, RawFd>,
    /// Route unique provisoire (étape 4 : serveurs rattachés à chaque listener).
    route: Rc<Route>,
}

impl EventLoop {
    /// Ouvre un listener par adresse. Un `bind` qui échoue (port occupé…) est
    /// signalé puis ignoré ; on n'abandonne que s'il ne reste aucun listener.
    pub fn new(addrs: &[SocketAddrV4], route: Route) -> io::Result<Self> {
        let epoll = Epoll::new(MAX_EVENTS)?;
        let mut listeners = HashMap::new();

        for &addr in addrs {
            let fd = match socket::listen_tcp(addr) {
                Ok(fd) => fd,
                Err(e) => {
                    eprintln!("localhost : impossible d'écouter sur {addr} : {e} (ignoré)");
                    continue;
                }
            };
            epoll.add(fd.as_raw_fd(), epoll::READ)?;
            println!("En écoute sur http://{addr}/");
            listeners.insert(fd.as_raw_fd(), Listener { fd, addr });
        }

        if listeners.is_empty() {
            return Err(io::Error::other("aucune adresse n'a pu être ouverte"));
        }
        Ok(Self {
            epoll,
            listeners,
            connections: HashMap::new(),
            cgi_pipes: HashMap::new(),
            route: Rc::new(route),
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
            // Étape 8 : balayage des connexions inactives.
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
                conn.on_writable()
            } else if event.readable {
                conn.on_readable()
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

        let mut conn = Connection::new(fd, peer, Rc::clone(&self.route));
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
