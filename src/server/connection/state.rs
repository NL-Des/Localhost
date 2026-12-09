use crate::cgi;
use crate::http::chunked::ChunkedDecoder;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// On attend la fin des en-têtes (`\r\n\r\n`).
    ReadingHeaders,
    /// Envoi de `HTTP/1.1 100 Continue` avant de lire le corps.
    SendingContinue,
    /// En-têtes reçus et retirés du tampon ; lecture du corps selon `BodyReader`.
    ReadingBody,
    /// Requête complète : on construit la réponse (aucune E/S réseau).
    Processing,
    /// Un script CGI tourne pour cette connexion. On continue d'écouter le
    /// socket : `recv` = 0 signale un client parti (le script est alors tué),
    /// et d'éventuelles requêtes pipelinées sont mises en attente dans le tampon.
    WaitingCgi,
    /// Réponse prête : on l'envoie par morceaux, un `send` par réveil.
    Writing,
}

/// Comment le corps en cours de lecture est délimité.
#[derive(Debug)]
pub enum BodyReader {
    /// Exactement N octets (`Content-Length`).
    Length(usize),
    /// `Transfer-Encoding: chunked`, décodé au fil de l'eau dans `request.body`.
    Chunked(ChunkedDecoder),
}

/// Verdict du balayage des timeouts pour une connexion.
#[derive(Debug, PartialEq, Eq)]
pub enum Timeout {
    /// Rien à faire.
    None,
    /// Fermer sans rien envoyer.
    Close,
    /// Une `408 Request Timeout` a été préparée ; elle part puis on ferme.
    Respond,
}

/// Ce que la boucle doit faire après un événement.
#[derive(Debug)]
pub enum Progress {
    /// Garder la connexion (en mettant à jour l'intérêt epoll si besoin).
    Continue,
    /// Fermer la connexion (via `close_connection`).
    Close,
    /// Lancer ce script CGI ; la connexion est passée en `WaitingCgi`.
    StartCgi(Box<cgi::Job>),
}
