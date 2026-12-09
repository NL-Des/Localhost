use super::COOKIE_NAME;

/// `Set-Cookie` pour l'identifiant `id`. `HttpOnly` : invisible pour le
/// JavaScript de la page ; `SameSite=Lax` : non envoyé par les requêtes
/// tierces (POST depuis un autre site).
pub fn set_cookie(id: &str) -> String {
    format!("{COOKIE_NAME}={id}; Path=/; HttpOnly; SameSite=Lax")
}

/// Paires `nom=valeur` d'un en-tête `Cookie: a=b; c=d`.
/// Les morceaux sans `=` sont ignorés, noms et valeurs trimés.
pub fn parse_cookies(header: &str) -> impl Iterator<Item = (&str, &str)> {
    header.split(';').filter_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        let name = name.trim();
        let value = value.trim().trim_matches('"');
        (!name.is_empty()).then_some((name, value))
    })
}

/// Valeur du cookie `name` (le premier s'il est répété).
pub fn cookie<'h>(header: &'h str, name: &str) -> Option<&'h str> {
    parse_cookies(header)
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v)
}
