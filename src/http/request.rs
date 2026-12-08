//! Parseur HTTP : ligne de requête et en-têtes.
//!
//! Le parseur est appelé par `Connection` une fois `\r\n\r\n` reçu ; il ne lit
//! rien lui-même. Le corps est ensuite accumulé par la connexion selon
//! `BodyKind`. Toute erreur renvoie le statut à répondre (la connexion est
//! ensuite fermée).

use super::status::Status;

/// Au-delà, des en-têtes sans `\r\n\r\n` sont refusés (431).
pub const MAX_HEADER_SIZE: usize = 8 * 1024;
/// Nombre maximal de lignes d'en-tête (431 au-delà).
const MAX_HEADERS: usize = 100;
/// Longueur maximale de la cible de la requête (414 au-delà).
pub const MAX_URI_LENGTH: usize = 4096;

/// En-têtes encore incomplets (`buf` sans `\r\n\r\n`) : déjà trop longs ?
/// 414 si c'est la ligne de requête qui déborde (URI géante), sinon 431.
pub fn oversized_head(buf: &[u8]) -> Option<Status> {
    let line_end = buf.windows(2).position(|w| w == b"\r\n");
    let line_len = line_end.unwrap_or(buf.len());
    // Méthode + espaces + version : quelques dizaines d'octets de marge.
    if line_len > MAX_URI_LENGTH + 32 {
        return Some(Status::URI_TOO_LONG);
    }
    (buf.len() > MAX_HEADER_SIZE).then_some(Status::HEADER_FIELDS_TOO_LARGE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Head,
    Post,
    Put,
    Delete,
    Connect,
    Options,
    Trace,
    Patch,
}

impl Method {
    /// Méthode connue ? (`None` → 501 Not Implemented.)
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "GET" => Method::Get,
            "HEAD" => Method::Head,
            "POST" => Method::Post,
            "PUT" => Method::Put,
            "DELETE" => Method::Delete,
            "CONNECT" => Method::Connect,
            "OPTIONS" => Method::Options,
            "TRACE" => Method::Trace,
            "PATCH" => Method::Patch,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Head => "HEAD",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
            Method::Connect => "CONNECT",
            Method::Options => "OPTIONS",
            Method::Trace => "TRACE",
            Method::Patch => "PATCH",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    Http10,
    Http11,
}

/// Comment le corps de la requête est délimité.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyKind {
    /// Exactement N octets (`Content-Length`, 0 s'il est absent).
    Length(usize),
    /// `Transfer-Encoding: chunked` (décodé à l'étape 5).
    Chunked,
}

#[derive(Debug)]
pub struct Request {
    pub method: Method,
    /// Cible brute, telle que reçue (pour le journal).
    pub target: String,
    /// Partie chemin de la cible, **non décodée** (pour les redirections).
    pub raw_path: String,
    /// Chemin décodé (`%XX`) et normalisé (`.`, `..`, `//`) ; commence par `/`.
    pub path: String,
    /// Ce qui suit `?`, brut (sans le `?`).
    pub query: String,
    pub version: Version,
    /// En-têtes dans l'ordre reçu ; noms en minuscules, valeurs trimées.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// Valeur du premier en-tête `name` (en minuscules).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers_all(name).next()
    }

    fn headers_all<'a, 'n>(&'a self, name: &'n str) -> impl Iterator<Item = &'a str> + use<'a, 'n> {
        self.headers
            .iter()
            .filter(move |(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// HTTP/1.1 : keep-alive sauf `Connection: close`.
    /// HTTP/1.0 : fermeture sauf `Connection: keep-alive`.
    pub fn keep_alive(&self) -> bool {
        let has = |token: &str| {
            self.headers_all("connection")
                .flat_map(|v| v.split(','))
                .any(|t| t.trim().eq_ignore_ascii_case(token))
        };
        match self.version {
            Version::Http11 => !has("close"),
            Version::Http10 => has("keep-alive"),
        }
    }
}

/// Analyse la ligne de requête et les en-têtes (`raw` = tout ce qui précède `\r\n\r\n`).
pub fn parse_head(raw: &[u8]) -> Result<(Request, BodyKind), Status> {
    let text = std::str::from_utf8(raw).map_err(|_| Status::BAD_REQUEST)?;
    // RFC 9112 §2.2 : des lignes vides avant la ligne de requête sont ignorées.
    let text = text.trim_start_matches("\r\n");
    let mut lines = text.split("\r\n");

    let request_line = lines.next().unwrap_or_default();
    let (method, target, version) = parse_request_line(request_line)?;

    let mut headers = Vec::new();
    for line in lines {
        if headers.len() >= MAX_HEADERS {
            return Err(Status::HEADER_FIELDS_TOO_LARGE);
        }
        headers.push(parse_header_line(line)?);
    }

    let (raw_path, query) = split_target(target)?;
    let decoded = percent_decode(raw_path)?;
    let path = normalize(&decoded)?;

    let request = Request {
        method,
        target: target.to_string(),
        raw_path: raw_path.to_string(),
        path,
        query: query.to_string(),
        version,
        headers,
        body: Vec::new(),
    };

    // `Host` obligatoire en HTTP/1.1, et jamais en double.
    let hosts = request.headers_all("host").count();
    if hosts > 1 || (hosts == 0 && version == Version::Http11) {
        return Err(Status::BAD_REQUEST);
    }

    let body = body_kind(&request)?;
    Ok((request, body))
}

/// `MÉTHODE SP cible SP HTTP/x.y`
fn parse_request_line(line: &str) -> Result<(Method, &str, Version), Status> {
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Status::BAD_REQUEST);
    };
    if method.is_empty() || !method.bytes().all(is_tchar) || target.is_empty() {
        return Err(Status::BAD_REQUEST);
    }
    if target.len() > MAX_URI_LENGTH {
        return Err(Status::URI_TOO_LONG);
    }

    let version = match version {
        "HTTP/1.1" => Version::Http11,
        "HTTP/1.0" => Version::Http10,
        v if looks_like_http_version(v) => return Err(Status::VERSION_NOT_SUPPORTED),
        _ => return Err(Status::BAD_REQUEST),
    };
    let method = Method::parse(method).ok_or(Status::NOT_IMPLEMENTED)?;
    Ok((method, target, version))
}

/// `HTTP/` suivi de chiffres et de points (`HTTP/2`, `HTTP/0.9`…).
fn looks_like_http_version(v: &str) -> bool {
    v.strip_prefix("HTTP/").is_some_and(|rest| {
        !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    })
}

/// `Nom: valeur`. Le nom ne peut contenir ni espace ni caractère de contrôle,
/// ce qui refuse aussi les lignes repliées (obs-fold, qui commencent par une espace).
fn parse_header_line(line: &str) -> Result<(String, String), Status> {
    let (name, value) = line.split_once(':').ok_or(Status::BAD_REQUEST)?;
    if name.is_empty() || !name.bytes().all(is_tchar) {
        return Err(Status::BAD_REQUEST);
    }
    let value = value.trim_matches([' ', '\t']);
    if value.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
        return Err(Status::BAD_REQUEST);
    }
    Ok((name.to_ascii_lowercase(), value.to_string()))
}

/// Caractères autorisés dans un « token » (méthode, nom d'en-tête), RFC 9110 §5.6.2.
fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// Sépare chemin et query. Accepte la forme absolue `http://hôte/chemin`.
fn split_target(target: &str) -> Result<(&str, &str), Status> {
    let origin = if target.starts_with('/') {
        target
    } else if let Some(rest) = target
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("http://"))
        .and_then(|_| target.get(7..))
    {
        rest.find('/').and_then(|i| rest.get(i..)).unwrap_or("/")
    } else {
        return Err(Status::BAD_REQUEST);
    };
    // Un fragment (`#…`) n'est jamais envoyé par un client correct : on l'ignore.
    let origin = origin.split('#').next().unwrap_or_default();
    Ok(origin.split_once('?').unwrap_or((origin, "")))
}

/// Décode les `%XX`. Séquence invalide, octet nul ou UTF-8 invalide → 400.
fn percent_decode(s: &str) -> Result<String, Status> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hi = bytes.next().and_then(hex_value);
            let lo = bytes.next().and_then(hex_value);
            let (Some(hi), Some(lo)) = (hi, lo) else {
                return Err(Status::BAD_REQUEST);
            };
            out.push(hi << 4 | lo);
        } else {
            out.push(b);
        }
    }
    if out.contains(&0) {
        return Err(Status::BAD_REQUEST);
    }
    String::from_utf8(out).map_err(|_| Status::BAD_REQUEST)
}

fn hex_value(b: u8) -> Option<u8> {
    char::from(b)
        .to_digit(16)
        .and_then(|d| u8::try_from(d).ok())
}

/// Résout `.`, `..` et les `/` multiples. Un `..` qui remonterait au-dessus de
/// la racine → 403. Le `/` final est conservé (il distingue un dossier).
pub fn normalize(path: &str) -> Result<String, Status> {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return Err(Status::FORBIDDEN);
                }
            }
            s => segments.push(s),
        }
    }
    let mut out = String::with_capacity(path.len());
    for segment in &segments {
        out.push('/');
        out.push_str(segment);
    }
    let trailing = path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    if out.is_empty() || trailing {
        out.push('/');
    }
    Ok(out)
}

/// `Content-Length` et `Transfer-Encoding` → délimitation du corps.
fn body_kind(request: &Request) -> Result<BodyKind, Status> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &str) -> Result<(Request, BodyKind), Status> {
        parse_head(raw.as_bytes())
    }

    #[test]
    fn simple_get() {
        let (req, body) =
            parse("GET /a/b.html?x=1&y=2 HTTP/1.1\r\nHost: ex\r\nX-Test:  v \t").unwrap();
        assert_eq!(req.method, Method::Get);
        assert_eq!(req.path, "/a/b.html");
        assert_eq!(req.query, "x=1&y=2");
        assert_eq!(req.header("host"), Some("ex"));
        assert_eq!(req.header("x-test"), Some("v"));
        assert_eq!(body, BodyKind::Length(0));
        assert!(req.keep_alive());
    }

    #[test]
    fn request_line_errors() {
        assert_eq!(
            parse("GET / HTTP/1.1 x\r\nHost: a").unwrap_err(),
            Status::BAD_REQUEST
        );
        assert_eq!(
            parse("GET  / HTTP/1.1\r\nHost: a").unwrap_err(),
            Status::BAD_REQUEST
        );
        assert_eq!(
            parse("GET / HTTP/2.0\r\nHost: a").unwrap_err(),
            Status::VERSION_NOT_SUPPORTED
        );
        assert_eq!(
            parse("GET / FOO/1.1\r\nHost: a").unwrap_err(),
            Status::BAD_REQUEST
        );
        assert_eq!(
            parse("BREW / HTTP/1.1\r\nHost: a").unwrap_err(),
            Status::NOT_IMPLEMENTED
        );
        assert_eq!(
            parse("GET relative HTTP/1.1\r\nHost: a").unwrap_err(),
            Status::BAD_REQUEST
        );
    }

    #[test]
    fn host_rules() {
        assert_eq!(parse("GET / HTTP/1.1").unwrap_err(), Status::BAD_REQUEST);
        assert!(parse("GET / HTTP/1.0").is_ok());
        assert_eq!(
            parse("GET / HTTP/1.1\r\nHost: a\r\nHost: b").unwrap_err(),
            Status::BAD_REQUEST
        );
    }

    #[test]
    fn header_errors() {
        assert_eq!(
            parse("GET / HTTP/1.1\r\nHost: a\r\nsans-deux-points").unwrap_err(),
            Status::BAD_REQUEST
        );
        assert_eq!(
            parse("GET / HTTP/1.1\r\nHost : a").unwrap_err(),
            Status::BAD_REQUEST
        );
        assert_eq!(
            parse("GET / HTTP/1.1\r\nHost: a\r\n replié").unwrap_err(),
            Status::BAD_REQUEST
        );
    }

    #[test]
    fn keep_alive_rules() {
        let (req, _) = parse("GET / HTTP/1.1\r\nHost: a\r\nConnection: Close").unwrap();
        assert!(!req.keep_alive());
        let (req, _) = parse("GET / HTTP/1.0").unwrap();
        assert!(!req.keep_alive());
        let (req, _) = parse("GET / HTTP/1.0\r\nConnection: keep-alive").unwrap();
        assert!(req.keep_alive());
    }

    #[test]
    fn body_rules() {
        let (_, body) = parse("POST / HTTP/1.1\r\nHost: a\r\ncontent-LENGTH: 12").unwrap();
        assert_eq!(body, BodyKind::Length(12));
        let (_, body) = parse("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked").unwrap();
        assert_eq!(body, BodyKind::Chunked);
        assert_eq!(
            parse("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 3\r\nTransfer-Encoding: chunked")
                .unwrap_err(),
            Status::BAD_REQUEST
        );
        assert_eq!(
            parse("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: -1").unwrap_err(),
            Status::BAD_REQUEST
        );
        assert_eq!(
            parse("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: abc").unwrap_err(),
            Status::BAD_REQUEST
        );
        assert_eq!(
            parse("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\nContent-Length: 2")
                .unwrap_err(),
            Status::BAD_REQUEST
        );
        assert_eq!(
            parse("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: gzip").unwrap_err(),
            Status::NOT_IMPLEMENTED
        );
    }

    #[test]
    fn decoding_and_normalization() {
        let (req, _) = parse("GET /a%20b/./c//d/../e HTTP/1.1\r\nHost: a").unwrap();
        assert_eq!(req.path, "/a b/c/e");
        assert_eq!(req.raw_path, "/a%20b/./c//d/../e");
        assert_eq!(
            parse("GET /../etc/passwd HTTP/1.1\r\nHost: a").unwrap_err(),
            Status::FORBIDDEN
        );
        assert_eq!(
            parse("GET /%2e%2e/etc/passwd HTTP/1.1\r\nHost: a").unwrap_err(),
            Status::FORBIDDEN
        );
        assert_eq!(
            parse("GET /a/%2E%2E/%2e%2e/x HTTP/1.1\r\nHost: a").unwrap_err(),
            Status::FORBIDDEN
        );
        assert_eq!(
            parse("GET /%zz HTTP/1.1\r\nHost: a").unwrap_err(),
            Status::BAD_REQUEST
        );
        assert_eq!(
            parse("GET /%00 HTTP/1.1\r\nHost: a").unwrap_err(),
            Status::BAD_REQUEST
        );
        let (req, _) = parse("GET http://ex.com/x?q HTTP/1.1\r\nHost: ex.com").unwrap();
        assert_eq!((req.path.as_str(), req.query.as_str()), ("/x", "q"));
    }

    #[test]
    fn normalize_keeps_trailing_slash() {
        assert_eq!(normalize("/").unwrap(), "/");
        assert_eq!(normalize("").unwrap(), "/");
        assert_eq!(normalize("/a/").unwrap(), "/a/");
        assert_eq!(normalize("/a/b/..").unwrap(), "/a/");
        assert_eq!(normalize("/a/..").unwrap(), "/");
        assert_eq!(normalize("/a").unwrap(), "/a");
        assert_eq!(normalize("/..").unwrap_err(), Status::FORBIDDEN);
    }
}
