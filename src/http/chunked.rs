//! Décodeur `Transfer-Encoding: chunked`, alimenté au fil des `recv`.
//!
//! ```text
//! Size -> Data -> DataCrlf -> Size -> … -> (taille 0) -> Trailer -> Done
//! ```
//!
//! Chaque appel à `feed` consomme ce qu'il peut des octets reçus et ajoute
//! les données décodées au corps. Une ligne incomplète (taille, trailer) n'est
//! pas consommée : elle sera relue, complétée, au prochain appel.

use super::status::Status;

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

    /// Décode le plus possible de `input`, ajoute les données à `out` et
    /// renvoie le nombre d'octets consommés. Erreur → statut à répondre.
    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<usize, Status> {
        let mut pos = 0;
        loop {
            let rest = input.get(pos..).unwrap_or_default();
            match self.state {
                State::Done => return Ok(pos),
                State::Size => {
                    let Some(line) = take_line(rest, MAX_SIZE_LINE)? else {
                        return Ok(pos);
                    };
                    pos += line.len() + 2;
                    let size = parse_size(line)?;
                    if size > self.limit.saturating_sub(self.total) {
                        return Err(Status::PAYLOAD_TOO_LARGE);
                    }
                    self.state = if size == 0 {
                        State::Trailer
                    } else {
                        State::Data(size)
                    };
                }
                State::Data(remaining) => {
                    if rest.is_empty() {
                        return Ok(pos);
                    }
                    let n = remaining.min(rest.len());
                    out.extend_from_slice(rest.get(..n).unwrap_or_default());
                    pos += n;
                    self.total += n;
                    self.state = if n == remaining {
                        State::DataCrlf
                    } else {
                        State::Data(remaining - n)
                    };
                }
                State::DataCrlf => {
                    let Some(crlf) = rest.get(..2) else {
                        return Ok(pos);
                    };
                    if crlf != b"\r\n" {
                        return Err(Status::BAD_REQUEST);
                    }
                    pos += 2;
                    self.state = State::Size;
                }
                State::Trailer => {
                    let room = MAX_TRAILER.saturating_sub(self.trailer_len);
                    let Some(line) = take_line(rest, room)? else {
                        return Ok(pos);
                    };
                    pos += line.len() + 2;
                    self.trailer_len += line.len() + 2;
                    if line.is_empty() {
                        self.state = State::Done;
                    }
                    // Les champs de fin sont ignorés.
                }
            }
        }
    }
}

/// Ligne terminée par `\r\n` au début de `input` (sans le `\r\n`).
/// `None` si elle n'est pas encore complète ; trop longue → 400.
fn take_line(input: &[u8], max: usize) -> Result<Option<&[u8]>, Status> {
    match input.windows(2).position(|w| w == b"\r\n") {
        Some(end) if end <= max => Ok(input.get(..end)),
        Some(_) => Err(Status::BAD_REQUEST),
        None if input.len() > max => Err(Status::BAD_REQUEST),
        None => Ok(None),
    }
}

/// `1a3f` ou `1a3f;ext=val` → taille. Vide ou non hexadécimal → 400.
fn parse_size(line: &[u8]) -> Result<usize, Status> {
    let digits = line.split(|&b| b == b';').next().unwrap_or_default();
    let digits = digits.trim_ascii();
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_hexdigit) {
        return Err(Status::BAD_REQUEST);
    }
    let text = std::str::from_utf8(digits).map_err(|_| Status::BAD_REQUEST)?;
    // Trop grand pour un usize : forcément au-dessus de la limite.
    usize::from_str_radix(text, 16).map_err(|_| Status::PAYLOAD_TOO_LARGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_all(input: &[u8], limit: usize) -> Result<(Vec<u8>, usize, bool), Status> {
        let mut dec = ChunkedDecoder::new(limit);
        let mut out = Vec::new();
        let used = dec.feed(input, &mut out)?;
        Ok((out, used, dec.is_done()))
    }

    #[test]
    fn whole_body() {
        let input = b"5\r\nhello\r\n7;ext=1\r\n, world\r\n0\r\nX-Fin: 1\r\n\r\nGET /suivante";
        let (out, used, done) = decode_all(input, 100).unwrap();
        assert_eq!(out, b"hello, world");
        assert!(done);
        assert_eq!(&input[used..], b"GET /suivante");
    }

    #[test]
    fn byte_by_byte() {
        let input = b"A\r\n0123456789\r\n1\r\n\x00\r\n0\r\n\r\n";
        let mut dec = ChunkedDecoder::new(100);
        let mut out = Vec::new();
        let mut buf = Vec::new();
        for &b in input {
            buf.push(b);
            let used = dec.feed(&buf, &mut out).unwrap();
            buf.drain(..used);
        }
        assert!(dec.is_done());
        assert!(buf.is_empty());
        assert_eq!(out, b"0123456789\x00");
    }

    #[test]
    fn errors() {
        assert_eq!(decode_all(b"zz\r\n", 100).unwrap_err(), Status::BAD_REQUEST);
        assert_eq!(decode_all(b"\r\n", 100).unwrap_err(), Status::BAD_REQUEST);
        assert_eq!(
            decode_all(b"3\r\nabcX\r\n", 100).unwrap_err(),
            Status::BAD_REQUEST
        );
        assert_eq!(
            decode_all(b"ffffffffffffffffffff\r\n", 100).unwrap_err(),
            Status::PAYLOAD_TOO_LARGE
        );
        assert_eq!(
            decode_all(&[b'1'; 2000], 100).unwrap_err(),
            Status::BAD_REQUEST
        );
    }

    #[test]
    fn limit() {
        assert!(decode_all(b"5\r\nhello\r\n0\r\n\r\n", 5).is_ok());
        assert_eq!(
            decode_all(b"3\r\nabc\r\n3\r\ndef\r\n", 5).unwrap_err(),
            Status::PAYLOAD_TOO_LARGE
        );
    }
}
