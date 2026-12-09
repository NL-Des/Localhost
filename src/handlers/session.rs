//! Page de démonstration des sessions (`session on` dans une route) :
//! un compteur de visites propre à chaque navigateur (audit Q22).

use std::time::Instant;

use super::error_page;
use crate::http::request::Request;
use crate::http::response::Response;
use crate::http::status::Status;
use crate::log;
use crate::session::{self, Sessions};

const VISITS: &str = "visits";

pub fn handle(request: &Request, sessions: &mut Sessions) -> Response {
    let (id, session, created) =
        match sessions.get_or_create(request.header("cookie"), Instant::now()) {
            Ok(found) => found,
            Err(e) => {
                log::error!("session : {e}");
                return error_page::response(Status::INTERNAL_SERVER_ERROR);
            }
        };

    let visits = session
        .data
        .get(VISITS)
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
        .saturating_add(1);
    session.data.insert(VISITS.to_string(), visits.to_string());

    let status = if created {
        "Nouvelle session : le serveur vient d'envoyer le cookie."
    } else {
        "Session reconnue grâce au cookie envoyé par le navigateur."
    };
    let body = format!(
        "<!DOCTYPE html>\n\
         <html lang=\"fr\">\n\
         <head><meta charset=\"utf-8\"><title>Session</title></head>\n\
         <body>\n\
         \x20 <h1>Visites : {visits}</h1>\n\
         \x20 <p>{status}</p>\n\
         \x20 <p>Identifiant : <code>{id}</code></p>\n\
         \x20 <p><a href=\"\">Recharger</a></p>\n\
         </body>\n\
         </html>\n"
    );

    let response = Response::new(Status::OK)
        .body(body.into_bytes(), "text/html; charset=utf-8")
        // Sinon le navigateur pourrait réafficher l'ancienne page sans requête.
        .header("Cache-Control", "no-store");
    if created {
        response.header("Set-Cookie", session::set_cookie(&id))
    } else {
        response
    }
}
