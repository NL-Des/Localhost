//! Balayage périodique : sessions expirées (étape 6), puis connexions et CGI
//! inactifs depuis trop longtemps (étape 8).

use std::time::{Duration, Instant};

/// Intervalle minimal entre deux balayages : sous charge, la boucle tourne
/// bien plus souvent qu'`epoll_wait` n'expire, inutile de tout parcourir à chaque tour.
const SWEEP_INTERVAL: Duration = Duration::from_secs(1);

pub struct Sweeper {
    last: Instant,
}

impl Sweeper {
    pub fn new(now: Instant) -> Self {
        Self { last: now }
    }

    /// Vrai (et réarmé) si un balayage est dû.
    pub fn due(&mut self, now: Instant) -> bool {
        if now.saturating_duration_since(self.last) < SWEEP_INTERVAL {
            return false;
        }
        self.last = now;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn once_per_interval() {
        let t0 = Instant::now();
        let mut s = Sweeper::new(t0);
        assert!(!s.due(t0));
        assert!(s.due(t0 + SWEEP_INTERVAL));
        assert!(!s.due(t0 + SWEEP_INTERVAL + Duration::from_millis(500)));
        assert!(s.due(t0 + 2 * SWEEP_INTERVAL));
    }
}
