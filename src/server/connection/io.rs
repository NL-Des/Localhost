use std::time::Instant;

use super::{Connection, Progress, State};
use crate::log;
use crate::net::{self, socket};
use crate::session::Sessions;

/// Taille lue par un `recv`.
const READ_CHUNK: usize = 16 * 1024;

impl Connection {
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
                log::error!("{} : lecture du fichier : {e}", self.peer);
                return Progress::Close;
            }
            self.write_pos = 0;
            if file.is_done() {
                self.file = None;
            }
        }

        if let Err(progress) = self.send_pending() {
            return progress;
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
        if let Err(progress) = self.send_pending() {
            return progress;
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

    fn send_pending(&mut self) -> Result<(), Progress> {
        let pending = self.write_buf.get(self.write_pos..).unwrap_or_default();
        match socket::send(&self.fd, pending) {
            Ok(n) => {
                self.write_pos += n;
                self.last_activity = Instant::now();
                Ok(())
            }
            Err(e) if net::is_transient(&e) => Err(Progress::Continue),
            Err(_) => Err(Progress::Close),
        }
    }
}
