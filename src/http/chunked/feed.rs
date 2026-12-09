//! Décodage proprement dit : `ChunkedDecoder::feed`.

use super::{ChunkedDecoder, MAX_SIZE_LINE, MAX_TRAILER, State};
use crate::http::status::Status;

impl ChunkedDecoder {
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
    match crate::http::find(input, b"\r\n") {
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
