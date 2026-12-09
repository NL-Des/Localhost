use std::os::fd::RawFd;
use std::time::Instant;

use super::EventLoop;
use crate::log;
use crate::server::connection::Timeout;

impl EventLoop {
    /// Au plus une fois par seconde : sessions expirées, connexions inactives.
    pub(super) fn sweep(&mut self, now: Instant) {
        if !self.sweeper.due(now) {
            return;
        }
        let expired = self.sessions.expire(now);
        if expired > 0 {
            log::error!("{expired} session(s) expirée(s)");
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

    /// Met à jour l'intérêt epoll si l'état de la connexion l'a changé.
    pub(super) fn update_interest(&mut self, fd: RawFd) {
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
                log::error!("epoll mod {fd} : {e}");
                self.close_connection(fd);
            }
        }
    }

    /// **Seul** chemin de fermeture d'un client : retrait d'epoll, nettoyage du
    /// CGI associé, retrait de la table, puis `close` (Drop de l'`OwnedFd`).
    pub(super) fn close_connection(&mut self, fd: RawFd) {
        let Some(conn) = self.connections.remove(&fd) else {
            return;
        };
        if let Err(e) = self.epoll.delete(fd) {
            log::error!("epoll del {fd} : {e}");
        }
        // Client parti pendant un CGI : le script est tué, ses pipes fermés.
        self.abort_cgi(fd);
        drop(conn); // close(fd)
    }
}
