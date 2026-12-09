//! Délimitation du corps de la requête.

use super::{BodyKind, Request};
use crate::http::status::Status;

/// `Content-Length` et `Transfer-Encoding` → délimitation du corps.
pub(super) fn body_kind(request: &Request) -> Result<BodyKind, Status> {
    let te = request.header("transfer-encoding");
    let mut lengths = request.headers_all("content-length");
    let first_length = lengths.next();

    if let Some(te) = te {
        // Les deux à la fois : risque de « request smuggling » → 400.
        if first_length.is_some() {
            return Err(Status::BAD_REQUEST);
        }
        return if te.eq_ignore_ascii_case("chunked") {
            Ok(BodyKind::Chunked)
        } else {
            Err(Status::NOT_IMPLEMENTED)
        };
    }

    let Some(first) = first_length else {
        return Ok(BodyKind::Length(0));
    };
    // Plusieurs `Content-Length` : acceptés seulement s'ils sont identiques.
    if lengths.any(|other| other != first) {
        return Err(Status::BAD_REQUEST);
    }
    if first.is_empty() || !first.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Status::BAD_REQUEST);
    }
    // Trop grand pour un usize : forcément au-dessus de toute limite.
    first
        .parse()
        .map(BodyKind::Length)
        .map_err(|_| Status::PAYLOAD_TOO_LARGE)
}
