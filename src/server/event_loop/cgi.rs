use std::os::fd::RawFd;
use std::time::{Duration, Instant};

use super::EventLoop;
use crate::cgi::{self, output};
use crate::handlers::error_page;
use crate::http::response::Response;
use crate::http::status::Status;
use crate::log;
use crate::net::epoll::{self, Event};

/// Durée maximale d'un script CGI : au-delà, SIGKILL et 504.
const CGI_TIMEOUT: Duration = Duration::from_secs(10);

impl EventLoop {
    /// Lance le script et enregistre ses pipes dans epoll (stdin en écriture
    /// s'il y a un corps à transmettre, stdout en lecture).
    pub(super) fn start_cgi(&mut self, client: RawFd, job: cgi::Job) {
        let name = job.name.clone();
        let process = match cgi::spawn(job) {
            Ok(process) => process,
            Err(e) => {
                log::error!("cgi {name} : lancement impossible : {e}");
                self.answer_cgi(client, internal_error());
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
                log::error!("cgi {name} : epoll add {pipe} : {e}");
                self.abort_cgi(client);
                self.answer_cgi(client, internal_error());
                return;
            }
            self.cgis.add_pipe(pipe, client);
        }
        self.update_interest(client);
    }

    /// Un pipe CGI est prêt : **une** écriture (stdin) ou **une** lecture (stdout).
    pub(super) fn on_cgi_pipe(&mut self, client: RawFd, event: Event) {
        let Some(process) = self.cgis.get_mut(client) else {
            self.cgis.forget_pipe(event.fd);
            return;
        };
        if process.stdin_fd() == Some(event.fd) {
            // EPOLLERR sur stdin : le script a fermé son entrée.
            let done = event.failed || !matches!(process.write_input(), Ok(false));
            if done {
                self.release_pipe(event.fd);
                if let Some(process) = self.cgis.get_mut(client) {
                    process.close_stdin();
                }
            }
        } else if process.stdout_fd() == Some(event.fd) {
            // EPOLLHUP sur stdout : le script a fermé, mais des données peuvent rester.
            match process.read_output() {
                Ok(false) => return,
                Ok(true) => {
                    self.release_pipe(event.fd);
                    if let Some(process) = self.cgis.get_mut(client) {
                        process.close_stdout();
                    }
                }
                Err(e) => {
                    log::error!("cgi {} : lecture : {e}", process.name);
                    self.abort_cgi(client);
                    self.answer_cgi(client, internal_error());
                    return;
                }
            }
        }
        self.try_finish_cgi(client);
    }

    /// Si le script a fermé sa sortie et s'est terminé, construit la réponse.
    fn try_finish_cgi(&mut self, client: RawFd) {
        let Some(process) = self.cgis.get_mut(client) else {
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
                log::error!("cgi {name} : sortie invalide : {e}");
                internal_error()
            })
        } else {
            log::error!("cgi {name} : {exit}");
            internal_error()
        };
        self.answer_cgi(client, response);
    }

    /// À chaque tour de boucle : `waitpid(WNOHANG)` des scripts en cours et
    /// des scripts tués (pas de zombie), et timeout des scripts trop longs.
    pub(super) fn poll_cgis(&mut self, now: Instant) {
        self.cgis.reap_orphans();
        if self.cgis.is_empty() {
            return;
        }
        for client in self.cgis.clients() {
            let Some(process) = self.cgis.get_mut(client) else {
                continue;
            };
            process.try_wait();
            if process.elapsed(now) > CGI_TIMEOUT {
                log::error!(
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
            log::error!("epoll del {pipe} : {e}");
        }
        self.cgis.forget_pipe(pipe);
    }

    /// Désenregistre les pipes du script de `client`, les ferme et tue le
    /// script s'il tourne encore (il sera récupéré plus tard par `waitpid`).
    pub(super) fn abort_cgi(&mut self, client: RawFd) {
        let Some(process) = self.cgis.take(client) else {
            return;
        };
        for pipe in [process.stdin_fd(), process.stdout_fd()]
            .into_iter()
            .flatten()
        {
            self.release_pipe(pipe);
        }
        if let Some(pid) = process.kill() {
            self.cgis.push_orphan(pid);
        }
    }

    /// Envoie la réponse du CGI au client.
    fn answer_cgi(&mut self, client: RawFd, response: Response) {
        if let Some(conn) = self.connections.get_mut(&client) {
            conn.finish_cgi(response);
        }
        self.update_interest(client);
    }
}

fn internal_error() -> Response {
    error_page::response(Status::INTERNAL_SERVER_ERROR)
}
