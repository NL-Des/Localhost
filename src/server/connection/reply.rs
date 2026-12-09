use super::{Connection, Progress, State};
use crate::http::request::{self, Request};
use crate::http::response::Response;
use crate::http::router;
use crate::http::status::Status;
use crate::log;

impl Connection {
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
    pub(super) fn fail(&mut self, status: Status) -> Progress {
        self.keep_alive = false;
        self.read_buf.clear();
        match self.request.take() {
            Some(request) => {
                let response = router::error_for(&self.servers, &request, status);
                self.respond(&request, response);
            }
            None => {
                let elapsed = self.elapsed();
                log::error!(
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
    pub(super) fn respond(&mut self, request: &Request, response: Response) {
        let elapsed = self.elapsed();
        log::access(
            self.peer,
            request.method.as_str(),
            &request.target,
            response.status().code(),
            &elapsed,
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
