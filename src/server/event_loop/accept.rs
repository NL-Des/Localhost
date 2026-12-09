use std::os::fd::RawFd;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::EventLoop;
use crate::log;
use crate::net::{self, epoll, socket};
use crate::server::connection::Connection;

/// Au-delà, les listeners sont mis en pause jusqu'à ce qu'une connexion se
/// ferme (les clients attendent dans la file `listen` du noyau). Laisse de la
/// marge sous la limite usuelle de 1024 fd pour les pipes CGI et les fichiers.
const MAX_CONNECTIONS: usize = 768;
/// Après un `accept` en échec faute de descripteurs (EMFILE…), délai avant
/// de réessayer. Sans cette pause, le listener resterait prêt et la boucle
/// tournerait à vide (epoll en level-triggered).
pub const ACCEPT_RETRY: Duration = Duration::from_millis(100);

impl EventLoop {
    /// Le listener est lisible : **un** `accept`, puis enregistrement du client en lecture.
    pub(super) fn accept_one(&mut self, listener_fd: RawFd) {
        let Some(listener) = self.listeners.get(&listener_fd) else {
            return;
        };
        let (fd, peer) = match socket::accept(&listener.fd) {
            Ok(accepted) => accepted,
            Err(e) if net::is_transient(&e) => return, // un autre réveil a déjà pris le client
            Err(e) if net::is_resource_exhausted(&e) => {
                // EMFILE… : le client reste dans la file du noyau ; on réessaie plus tard.
                log::error!(
                    "accept sur {} : {e} (nouvel essai dans {ACCEPT_RETRY:?})",
                    listener.addr
                );
                self.pause_accept(Instant::now() + ACCEPT_RETRY);
                return;
            }
            Err(e) => {
                // ECONNABORTED… : ce client-là est perdu, les autres continuent.
                log::error!("accept sur {} : {e}", listener.addr);
                return;
            }
        };

        let mut conn = Connection::new(fd, listener.addr, peer, Rc::clone(&listener.servers));
        let raw = conn.raw_fd();
        let interest = conn.interest();
        if let Err(e) = self.epoll.add(raw, interest) {
            log::error!("epoll add {raw} : {e}");
            return; // `conn` est détruit ici : le socket est fermé
        }
        conn.registered = interest;
        self.connections.insert(raw, conn);
        if self.connections.len() >= MAX_CONNECTIONS {
            log::error!("{MAX_CONNECTIONS} connexions ouvertes : nouvelles connexions en attente");
            self.pause_accept(Instant::now());
        }
    }

    /// Retire les listeners d'epoll jusqu'à `until` (au moins).
    fn pause_accept(&mut self, until: Instant) {
        if self.accept_paused.is_none() {
            for &fd in self.listeners.keys() {
                if let Err(e) = self.epoll.modify(fd, epoll::NONE) {
                    log::error!("epoll mod listener {fd} : {e}");
                }
            }
        }
        self.accept_paused = Some(until);
    }

    /// Réactive les listeners si le délai est passé et qu'il y a de la place.
    pub(super) fn resume_accept(&mut self, now: Instant) {
        let Some(until) = self.accept_paused else {
            return;
        };
        if now < until || self.connections.len() >= MAX_CONNECTIONS {
            return;
        }
        for &fd in self.listeners.keys() {
            if let Err(e) = self.epoll.modify(fd, epoll::READ) {
                log::error!("epoll mod listener {fd} : {e}");
            }
        }
        self.accept_paused = None;
    }
}
