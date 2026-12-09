use std::time::Instant;

use super::state::BodyReader;
use super::{Connection, Progress, State};
use crate::cgi;
use crate::http::chunked::ChunkedDecoder;
use crate::http::find;
use crate::http::request::{self, BodyKind, Request, Version};
use crate::http::router::{self, Handled};
use crate::http::status::Status;
use crate::session::Sessions;

/// Réponse intermédiaire à `Expect: 100-continue`.
const CONTINUE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";

impl Connection {
    /// Fait avancer la machine à états avec les octets déjà reçus.
    /// Uniquement du calcul en mémoire : aucune E/S réseau ici.
    pub(super) fn advance(&mut self, sessions: &mut Sessions) -> Progress {
        loop {
            let step = match self.state {
                State::ReadingHeaders => self.read_headers(),
                State::ReadingBody => self.read_body(),
                State::Processing => Some(self.process(sessions)),
                State::SendingContinue | State::WaitingCgi | State::Writing => {
                    Some(Progress::Continue)
                }
            };
            if let Some(progress) = step {
                return progress;
            }
        }
    }

    fn read_headers(&mut self) -> Option<Progress> {
        if self.started.is_none() && !self.read_buf.is_empty() {
            self.started = Some(Instant::now());
        }
        let Some(end) = find(&self.read_buf, b"\r\n\r\n") else {
            if let Some(status) = request::oversized_head(&self.read_buf) {
                return Some(self.fail(status));
            }
            return Some(Progress::Continue);
        };
        if let Some(status) = request::oversized_head(self.read_buf.get(..end).unwrap_or_default())
        {
            return Some(self.fail(status));
        }
        let parsed = self
            .read_buf
            .get(..end)
            .ok_or(Status::BAD_REQUEST)
            .and_then(request::parse_head);
        match parsed {
            Ok((request, body)) => self.start_body(request, body, end),
            Err(status) => Some(self.fail(status)),
        }
    }

    fn start_body(&mut self, request: Request, body: BodyKind, end: usize) -> Option<Progress> {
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
            return Some(Progress::Continue);
        }

        // En-têtes consommés : le tampon commence au corps.
        self.read_buf.drain(..end + 4);
        self.body_reader = match body {
            BodyKind::Length(n) => BodyReader::Length(n),
            BodyKind::Chunked => BodyReader::Chunked(ChunkedDecoder::new(router::body_limit(
                &self.servers,
                &request,
            ))),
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
            return Some(Progress::Continue);
        }
        self.state = State::ReadingBody;
        None
    }

    fn read_body(&mut self) -> Option<Progress> {
        let Some(request) = self.request.as_mut() else {
            return Some(self.fail(Status::INTERNAL_SERVER_ERROR));
        };
        match &mut self.body_reader {
            BodyReader::Length(len) => {
                let len = *len;
                if self.read_buf.len() < len {
                    return Some(Progress::Continue);
                }
                // Ce qui suit le corps est la requête suivante (pipelining).
                request.body = self.read_buf.drain(..len).collect();
            }
            BodyReader::Chunked(decoder) => {
                match decoder.feed(&self.read_buf, &mut request.body) {
                    Ok(used) => {
                        self.read_buf.drain(..used);
                    }
                    Err(status) => return Some(self.fail(status)),
                }
                if !decoder.is_done() {
                    return Some(Progress::Continue);
                }
            }
        }
        self.state = State::Processing;
        None
    }

    fn process(&mut self, sessions: &mut Sessions) -> Progress {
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
                Progress::Continue
            }
            Handled::Cgi(mut job) => {
                // Le corps part sur le stdin du script ; la requête
                // est gardée pour le journal et les pages d'erreur.
                job.input = std::mem::take(&mut request.body);
                self.request = Some(request);
                self.state = State::WaitingCgi;
                Progress::StartCgi(Box::new(job))
            }
        }
    }
}

/// `Expect: 100-continue` (HTTP/1.1 seulement).
fn expects_continue(request: &Request) -> bool {
    request.version == Version::Http11
        && request
            .header("expect")
            .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
}
