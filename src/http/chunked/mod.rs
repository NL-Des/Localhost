//! Décodeur `Transfer-Encoding: chunked`, alimenté au fil des `recv`.
//!
//! ```text
//! Size -> Data -> DataCrlf -> Size -> … -> (taille 0) -> Trailer -> Done
//! ```
//!
//! Chaque appel à `feed` consomme ce qu'il peut des octets reçus et ajoute
//! les données décodées au corps. Une ligne incomplète (taille, trailer) n'est
//! pas consommée : elle sera relue, complétée, au prochain appel.

mod feed;
#[cfg(test)]
mod tests;

/// Longueur max d'une ligne de taille (extensions comprises).
const MAX_SIZE_LINE: usize = 1024;
/// Taille max cumulée des en-têtes de fin (trailers).
const MAX_TRAILER: usize = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Ligne `taille-hex[;extensions]\r\n`.
    Size,
    /// Encore `n` octets de données dans le morceau courant.
    Data(usize),
    /// `\r\n` qui termine les données d'un morceau.
    DataCrlf,
    /// Lignes d'en-têtes de fin, jusqu'à une ligne vide.
    Trailer,
    Done,
}

#[derive(Debug)]
pub struct ChunkedDecoder {
    state: State,
    /// Taille max du corps décodé (`client_body_size`) : 413 au-delà.
    limit: usize,
    /// Octets de données déjà décodés.
    total: usize,
    trailer_len: usize,
}

impl ChunkedDecoder {
    pub fn new(limit: usize) -> Self {
        Self {
            state: State::Size,
            limit,
            total: 0,
            trailer_len: 0,
        }
    }

    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }
}
