//! Boucle principale : `epoll_wait` puis dispatch des événements
//! (listeners, clients, pipes CGI).
//!
//! Un seul `Epoll` pour tout le serveur : un seul point d'attente, donc aucun
//! client ne peut bloquer les autres. Chaque réveil donne lieu à **une** seule
//! opération (accept, recv ou send) sur le fd concerné.

mod accept;
mod cgi;
mod lifecycle;
mod listeners;

use std::collections::HashMap;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::rc::Rc;
use std::time::Instant;

use super::cgi_table::CgiTable;
use super::connection::{Connection, Progress};
use super::timeout::Sweeper;
use crate::cgi::process;
use crate::config::ServerConfig;
use crate::log;
use crate::net::{self, epoll, epoll::Epoll, epoll::Event, socket};
use crate::session::{SESSION_TTL, Sessions};
use accept::ACCEPT_RETRY;
use listeners::{Listener, describe, group_by_address};

/// Nombre max d'événements traités par `epoll_wait`.
const MAX_EVENTS: usize = 1024;
/// `epoll_wait` se réveille au moins une fois par seconde (balayage des timeouts, étape 8).
const WAIT_TIMEOUT_MS: i32 = 1000;

pub struct EventLoop {
    epoll: Epoll,
    listeners: HashMap<RawFd, Listener>,
    connections: HashMap<RawFd, Connection>,
    cgis: CgiTable,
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
                    log::error!("localhost : impossible d'écouter sur {addr} : {e} (ignoré)");
                    continue;
                }
            };
            epoll.add(fd.as_raw_fd(), epoll::READ)?;
            log::info!("En écoute sur http://{addr}/ ({})", describe(&servers));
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
            cgis: CgiTable::default(),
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
        log::error!(
            "localhost : arrêt ({} connexion(s), {} CGI en cours)",
            self.connections.len(),
            self.cgis.len()
        );
        let clients: Vec<RawFd> = self.connections.keys().copied().collect();
        for fd in clients {
            self.close_connection(fd); // tue aussi le CGI du client
        }
        for pid in self.cgis.drain_orphans() {
            process::wait_blocking(pid);
        }
        self.listeners.clear(); // close() des sockets d'écoute
    }

    fn dispatch(&mut self, event: Event) {
        let fd = event.fd;

        if self.listeners.contains_key(&fd) {
            self.accept_one(fd);
            return;
        }
        if let Some(client) = self.cgis.owner_of(fd) {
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
}
