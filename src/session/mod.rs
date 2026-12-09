//! Cookies et sessions : table `session_id -> Session` gardée en mémoire.
//!
//! L'identifiant est tiré de l'aléa du noyau (`getrandom`, 16 octets encodés en
//! hex) : impossible à deviner. Le client le renvoie dans l'en-tête `Cookie` ;
//! un identifiant absent, inconnu ou expiré donne une nouvelle session et un
//! `Set-Cookie`. Les sessions inactives sont retirées par `expire`, appelé
//! depuis le balayage des timeouts de la boucle.

mod cookie;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::io;
use std::time::{Duration, Instant};

use crate::net;

pub use cookie::{cookie, set_cookie};

/// Nom du cookie qui porte l'identifiant.
pub const COOKIE_NAME: &str = "session_id";
/// Une session non utilisée pendant ce délai est supprimée.
pub const SESSION_TTL: Duration = Duration::from_secs(30 * 60);
/// Au-delà, la session la moins récemment utilisée est évincée : la mémoire
/// reste bornée même si des clients sans cookies (siege, curl…) en créent sans arrêt.
const MAX_SESSIONS: usize = 10_000;
/// Octets aléatoires par identifiant (32 caractères hex).
const ID_BYTES: usize = 16;

pub struct Session {
    /// Données libres de la session (ex. `visits` pour la démonstration).
    pub data: HashMap<String, String>,
    last_seen: Instant,
}

pub struct Sessions {
    table: HashMap<String, Session>,
    ttl: Duration,
}

impl Sessions {
    pub fn new(ttl: Duration) -> Self {
        Self {
            table: HashMap::new(),
            ttl,
        }
    }

    /// Session désignée par l'en-tête `Cookie`, sinon une nouvelle.
    /// Renvoie l'identifiant, la session (marquée comme vue à `now`) et
    /// `true` si elle vient d'être créée (il faut alors envoyer `Set-Cookie`).
    pub fn get_or_create(
        &mut self,
        cookie_header: Option<&str>,
        now: Instant,
    ) -> io::Result<(String, &mut Session, bool)> {
        let known = cookie_header
            .and_then(|h| cookie(h, COOKIE_NAME))
            .filter(|id| {
                self.table
                    .get(*id)
                    .is_some_and(|s| now.saturating_duration_since(s.last_seen) < self.ttl)
            })
            .map(str::to_string);

        let (id, created) = match known {
            Some(id) => (id, false),
            None => {
                let id = self.create(now)?;
                (id, true)
            }
        };
        let session = self
            .table
            .get_mut(&id)
            .ok_or_else(|| io::Error::other("session disparue"))?;
        session.last_seen = now;
        Ok((id, session, created))
    }

    /// Retire les sessions inactives depuis plus que le TTL ; renvoie leur nombre.
    pub fn expire(&mut self, now: Instant) -> usize {
        let before = self.table.len();
        let ttl = self.ttl;
        self.table
            .retain(|_, s| now.saturating_duration_since(s.last_seen) < ttl);
        before - self.table.len()
    }

    fn create(&mut self, now: Instant) -> io::Result<String> {
        if self.table.len() >= MAX_SESSIONS {
            self.evict_oldest();
        }
        // Une collision sur 128 bits est impossible en pratique ; on reboucle quand même.
        loop {
            let id = new_id()?;
            if !self.table.contains_key(&id) {
                let session = Session {
                    data: HashMap::new(),
                    last_seen: now,
                };
                self.table.insert(id.clone(), session);
                return Ok(id);
            }
        }
    }

    fn evict_oldest(&mut self) {
        let oldest = self
            .table
            .iter()
            .min_by_key(|(_, s)| s.last_seen)
            .map(|(id, _)| id.clone());
        if let Some(id) = oldest {
            self.table.remove(&id);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.table.len()
    }
}

fn new_id() -> io::Result<String> {
    let mut bytes = [0u8; ID_BYTES];
    net::random_bytes(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
