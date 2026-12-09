use std::time::{Duration, Instant};

use super::{Connection, State, Timeout};
use crate::http::status::Status;

/// Une requête commencée doit avoir tous ses en-têtes dans ce délai (sinon 408).
/// Compté depuis le premier octet : un client qui envoie un octet de temps en
/// temps (« slowloris ») ne peut pas garder la connexion indéfiniment.
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
/// Connexion keep-alive (ou neuve) sans aucune requête : fermeture silencieuse.
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
/// Pendant le corps : silence maximal entre deux `recv` (sinon 408).
const BODY_TIMEOUT: Duration = Duration::from_secs(20);
/// Pendant l'envoi : silence maximal entre deux `send` (client qui ne lit plus).
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

impl Connection {
    /// Appelé par le balayage périodique (une fois par seconde).
    /// Un CGI en cours a son propre délai, géré par la boucle.
    pub fn check_timeout(&mut self, now: Instant) -> Timeout {
        let idle = now.saturating_duration_since(self.last_activity);
        let timed_out = match self.state {
            State::ReadingHeaders => match self.started {
                // Rien reçu depuis la dernière réponse : keep-alive inactif.
                None if idle > IDLE_TIMEOUT => return Timeout::Close,
                None => false,
                Some(t) => now.saturating_duration_since(t) > HEADER_TIMEOUT,
            },
            State::ReadingBody => idle > BODY_TIMEOUT,
            // Le client ne lit pas ce qu'on lui envoie : inutile de lui répondre.
            State::SendingContinue | State::Writing if idle > SEND_TIMEOUT => {
                return Timeout::Close;
            }
            State::SendingContinue | State::Writing | State::Processing | State::WaitingCgi => {
                false
            }
        };
        if !timed_out {
            return Timeout::None;
        }
        // Le délai d'envoi de la 408 repart de maintenant.
        self.last_activity = now;
        self.fail(Status::REQUEST_TIMEOUT);
        Timeout::Respond
    }
}
