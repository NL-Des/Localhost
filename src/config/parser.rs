//! Parser : tokens -> arbre de blocs -> `ServerConfig` validés.
//!
//! 1. `build` assemble les tokens en un arbre de directives et de blocs.
//!    Une erreur ici (accolade manquante, `}` en trop…) est **fatale**.
//! 2. Chaque bloc `server` est validé séparément. Une erreur n'écarte que ce
//!    bloc : elle devient un avertissement et les autres serveurs démarrent.
//! 3. Les conflits entre serveurs (même `host:port` et même `server_name`,
//!    ou tous deux sans `server_name`) écartent le bloc déclaré en second.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;

use super::lexer::{self, Token, TokenKind};
use super::{DEFAULT_BODY_SIZE, Redirect, Route, ServerConfig};
use crate::http::request::{self, Method};
use crate::http::status::Status;

/// Profondeur maximale d'imbrication acceptée par `build` (protège la pile).
/// Seuls `server { route { } }` sont valides ; au-delà, l'erreur est signalée
/// lors de la validation du serveur concerné.
const MAX_DEPTH: usize = 8;

/// Message rattaché à une ligne du fichier (0 = le fichier entier).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub msg: String,
}

fn diag(line: usize, msg: impl Into<String>) -> Diagnostic {
    Diagnostic {
        line,
        msg: msg.into(),
    }
}

#[derive(Debug)]
pub struct Parsed {
    pub servers: Vec<ServerConfig>,
    /// Blocs écartés et avertissements (fichier de page d'erreur absent…).
    pub warnings: Vec<Diagnostic>,
    /// Nombre de blocs `server` lus, valides ou non.
    pub blocks: usize,
}

/// Analyse tout le fichier. `Err` = erreur de syntaxe, fatale.
/// `servers` peut être vide : c'est à l'appelant de le refuser.
pub fn parse(text: &str) -> Result<Parsed, Diagnostic> {
    let mut tokens = lexer::tokenize(text).into_iter();
    let nodes = build(&mut tokens, None, 0)?;

    let mut warnings = Vec::new();
    let mut servers = Vec::new();
    let mut number = 0;
    for node in nodes {
        match node {
            Node::Block {
                line,
                words,
                children,
            } if words == ["server"] => {
                number += 1;
                match server(number, line, children, &mut warnings) {
                    Ok(server) => servers.push(server),
                    Err(d) => {
                        warnings.push(diag(d.line, format!("server #{number} ignoré : {}", d.msg)))
                    }
                }
            }
            Node::Block { line, words, .. } | Node::Directive { line, words } => {
                return Err(diag(
                    line,
                    format!("attendu 'server {{ ... }}', trouvé '{}'", words.join(" ")),
                ));
            }
        }
    }

    let servers = remove_conflicts(servers, &mut warnings);
    Ok(Parsed {
        servers,
        warnings,
        blocks: number,
    })
}

// ---------------------------------------------------------------------------
// 1. Arbre de syntaxe
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum Node {
    /// `nom arg1 arg2…`
    Directive { line: usize, words: Vec<String> },
    /// `nom arg… { enfants }`
    Block {
        line: usize,
        words: Vec<String>,
        children: Vec<Node>,
    },
}

/// Lit des nœuds jusqu'à la `}` du bloc ouvert à la ligne `open` (ou jusqu'à
/// la fin du fichier au niveau supérieur).
fn build(
    tokens: &mut impl Iterator<Item = Token>,
    open: Option<usize>,
    depth: usize,
) -> Result<Vec<Node>, Diagnostic> {
    let mut nodes = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut line = 0;

    let flush = |nodes: &mut Vec<Node>, words: &mut Vec<String>, line: usize| {
        if !words.is_empty() {
            nodes.push(Node::Directive {
                line,
                words: std::mem::take(words),
            });
        }
    };

    loop {
        let Some(token) = tokens.next() else {
            if let Some(open) = open {
                return Err(diag(open, "bloc jamais fermé : '}' manquante"));
            }
            flush(&mut nodes, &mut words, line);
            return Ok(nodes);
        };
        match token.kind {
            TokenKind::Word(word) => {
                if words.is_empty() {
                    line = token.line;
                }
                words.push(word);
            }
            TokenKind::End => flush(&mut nodes, &mut words, line),
            TokenKind::Open => {
                if words.is_empty() {
                    return Err(diag(
                        token.line,
                        "'{' inattendue : elle doit suivre le nom du bloc sur la même ligne",
                    ));
                }
                if depth >= MAX_DEPTH {
                    return Err(diag(token.line, "blocs trop imbriqués"));
                }
                let children = build(tokens, Some(token.line), depth + 1)?;
                nodes.push(Node::Block {
                    line,
                    words: std::mem::take(&mut words),
                    children,
                });
            }
            TokenKind::Close => {
                if open.is_none() {
                    return Err(diag(token.line, "'}' inattendue : aucun bloc ouvert"));
                }
                flush(&mut nodes, &mut words, line);
                return Ok(nodes);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Validation d'un bloc `server`
// ---------------------------------------------------------------------------

fn server(
    number: usize,
    line: usize,
    children: Vec<Node>,
    warnings: &mut Vec<Diagnostic>,
) -> Result<ServerConfig, Diagnostic> {
    let mut host = None;
    let mut ports = None;
    let mut server_names = None;
    let mut error_pages = HashMap::new();
    let mut client_body_size = None;
    let mut routes: Vec<Route> = Vec::new();

    for node in children {
        match node {
            Node::Directive { line, words } => {
                let (name, args) = split(&words);
                match name {
                    "host" => set_once(&mut host, line, name, parse_host(line, args)?)?,
                    "ports" | "port" => set_once(&mut ports, line, name, parse_ports(line, args)?)?,
                    "server_name" => {
                        let names = at_least_one(line, name, args)?;
                        set_once(&mut server_names, line, name, names.to_vec())?;
                    }
                    "error_page" => add_error_pages(&mut error_pages, line, args, warnings)?,
                    "client_body_size" => {
                        let size = parse_size(line, one(line, name, args)?)?;
                        set_once(&mut client_body_size, line, name, size)?;
                    }
                    "route" => {
                        return Err(diag(line, "'route' attend un bloc : route /chemin { ... }"));
                    }
                    _ => return Err(diag(line, format!("directive inconnue '{name}'"))),
                }
            }
            Node::Block {
                line,
                words,
                children,
            } => {
                let (name, args) = split(&words);
                if name != "route" {
                    return Err(diag(line, format!("bloc inconnu '{name}'")));
                }
                let prefix = one(line, "route", args)?;
                let route = route(line, prefix, children, warnings)?;
                if routes.iter().any(|r| r.prefix == route.prefix) {
                    return Err(diag(line, format!("route '{}' en double", route.prefix)));
                }
                routes.push(route);
            }
        }
    }

    let Some(ports) = ports else {
        return Err(diag(line, "directive 'ports' manquante"));
    };
    if routes.is_empty() {
        return Err(diag(line, "aucune route"));
    }
    Ok(ServerConfig {
        number,
        line,
        host: host.unwrap_or(Ipv4Addr::LOCALHOST),
        ports,
        server_names: server_names.unwrap_or_default(),
        error_pages,
        client_body_size: client_body_size.unwrap_or(DEFAULT_BODY_SIZE),
        routes,
    })
}

/// `error_page 404 [500 …] ./chemin.html`
fn add_error_pages(
    pages: &mut HashMap<u16, PathBuf>,
    line: usize,
    args: &[String],
    warnings: &mut Vec<Diagnostic>,
) -> Result<(), Diagnostic> {
    let [codes @ .., path] = args else {
        return Err(diag(line, "error_page attend : error_page CODE... FICHIER"));
    };
    if codes.is_empty() {
        return Err(diag(line, "error_page attend : error_page CODE... FICHIER"));
    }
    let path = PathBuf::from(path);
    if !path.is_file() {
        warnings.push(diag(
            line,
            format!(
                "attention : page d'erreur '{}' introuvable, la page par défaut sera servie",
                path.display()
            ),
        ));
    }
    for code in codes {
        let code = code
            .parse::<u16>()
            .ok()
            .filter(|c| (400..=599).contains(c))
            .ok_or_else(|| diag(line, format!("code d'erreur invalide '{code}' (400 à 599)")))?;
        if pages.insert(code, path.clone()).is_some() {
            return Err(diag(line, format!("error_page {code} en double")));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Validation d'un bloc `route`
// ---------------------------------------------------------------------------

fn route(
    line: usize,
    prefix: &str,
    children: Vec<Node>,
    warnings: &mut Vec<Diagnostic>,
) -> Result<Route, Diagnostic> {
    let prefix = parse_prefix(line, prefix)?;
    let mut root = None;
    let mut methods = None;
    let mut index = None;
    let mut autoindex = None;
    let mut redirect = None;
    let mut cgi = HashMap::new();
    let mut client_body_size = None;
    let mut session = None;

    for node in children {
        let (line, words) = match node {
            Node::Directive { line, words } => (line, words),
            Node::Block { line, words, .. } => {
                return Err(diag(
                    line,
                    format!("bloc '{}' inattendu dans une route", words.join(" ")),
                ));
            }
        };
        let (name, args) = split(&words);
        match name {
            "root" => {
                let path = PathBuf::from(one(line, name, args)?);
                if !path.is_dir() {
                    warnings.push(diag(
                        line,
                        format!("attention : le dossier '{}' n'existe pas", path.display()),
                    ));
                }
                set_once(&mut root, line, name, path)?;
            }
            "methods" => set_once(&mut methods, line, name, parse_methods(line, args)?)?,
            "index" => set_once(&mut index, line, name, one(line, name, args)?.to_string())?,
            "autoindex" => set_once(&mut autoindex, line, name, on_off(line, name, args)?)?,
            "session" => set_once(&mut session, line, name, on_off(line, name, args)?)?,
            "redirect" => set_once(&mut redirect, line, name, parse_redirect(line, args)?)?,
            "cgi" => {
                let [ext, interpreter] = args else {
                    return Err(diag(line, "cgi attend : cgi .ext /chemin/interpréteur"));
                };
                if ext.len() < 2 || !ext.starts_with('.') {
                    return Err(diag(
                        line,
                        format!("extension CGI invalide '{ext}' (ex. .py)"),
                    ));
                }
                if cgi
                    .insert(ext.clone(), PathBuf::from(interpreter))
                    .is_some()
                {
                    return Err(diag(line, format!("cgi {ext} en double")));
                }
            }
            "client_body_size" => {
                let size = parse_size(line, one(line, name, args)?)?;
                set_once(&mut client_body_size, line, name, size)?;
            }
            _ => return Err(diag(line, format!("directive inconnue '{name}'"))),
        }
    }

    let session = session.unwrap_or(false);
    if root.is_none() && redirect.is_none() && !session {
        return Err(diag(
            line,
            format!("route '{prefix}' sans 'root' ni 'redirect'"),
        ));
    }
    Ok(Route {
        prefix,
        root,
        methods: methods.unwrap_or_else(|| vec![Method::Get]),
        index,
        autoindex: autoindex.unwrap_or(false),
        redirect,
        cgi,
        client_body_size,
        session,
    })
}

/// `on` / `off` (autoindex, session).
fn on_off(line: usize, name: &str, args: &[String]) -> Result<bool, Diagnostic> {
    match one(line, name, args)? {
        "on" => Ok(true),
        "off" => Ok(false),
        other => Err(diag(
            line,
            format!("{name} attend on ou off, pas '{other}'"),
        )),
    }
}

/// Préfixe normalisé (`/a//b/` → `/a/b`). Doit commencer par `/`.
fn parse_prefix(line: usize, prefix: &str) -> Result<String, Diagnostic> {
    let invalid = || diag(line, format!("préfixe de route invalide '{prefix}'"));
    if !prefix.starts_with('/') {
        return Err(invalid());
    }
    let normalized = request::normalize(prefix).map_err(|_| invalid())?;
    let trimmed = normalized.trim_end_matches('/');
    Ok(if trimmed.is_empty() { "/" } else { trimmed }.to_string())
}

fn parse_methods(line: usize, args: &[String]) -> Result<Vec<Method>, Diagnostic> {
    let names = at_least_one(line, "methods", args)?;
    let mut methods = Vec::new();
    for name in names {
        let method =
            Method::parse(name).ok_or_else(|| diag(line, format!("méthode inconnue '{name}'")))?;
        if !methods.contains(&method) {
            methods.push(method);
        }
    }
    Ok(methods)
}

/// `redirect /url` (301) ou `redirect 302 /url`.
fn parse_redirect(line: usize, args: &[String]) -> Result<Redirect, Diagnostic> {
    let (code, location) = match args {
        [location] => (301, location),
        [code, location] => {
            let code = code
                .parse::<u16>()
                .ok()
                .filter(|c| matches!(c, 301 | 302 | 303 | 307 | 308))
                .ok_or_else(|| {
                    diag(
                        line,
                        format!("code de redirection invalide '{code}' (301, 302, 303, 307, 308)"),
                    )
                })?;
            (code, location)
        }
        _ => return Err(diag(line, "redirect attend : redirect [CODE] URL")),
    };
    Ok(Redirect {
        status: Status(code),
        location: location.clone(),
    })
}

/// `127.0.0.1`, `0.0.0.0` ou `localhost`.
fn parse_host(line: usize, args: &[String]) -> Result<Ipv4Addr, Diagnostic> {
    let host = one(line, "host", args)?;
    if host == "localhost" {
        return Ok(Ipv4Addr::LOCALHOST);
    }
    host.parse().map_err(|_| {
        diag(
            line,
            format!("host invalide '{host}' (adresse IPv4 attendue)"),
        )
    })
}

fn parse_ports(line: usize, args: &[String]) -> Result<Vec<u16>, Diagnostic> {
    let mut ports = Vec::new();
    for arg in at_least_one(line, "ports", args)? {
        let port = arg
            .parse::<u16>()
            .ok()
            .filter(|&p| p != 0)
            .ok_or_else(|| diag(line, format!("port invalide '{arg}' (1 à 65535)")))?;
        if ports.contains(&port) {
            return Err(diag(
                line,
                format!("port {port} répété dans le même server"),
            ));
        }
        ports.push(port);
    }
    Ok(ports)
}

/// `1024`, `10K`, `10M`, `1G` (insensible à la casse).
fn parse_size(line: usize, s: &str) -> Result<usize, Diagnostic> {
    let invalid = || {
        diag(
            line,
            format!("taille invalide '{s}' (ex. 512, 10K, 10M, 1G)"),
        )
    };
    let (digits, factor) = match s.char_indices().last() {
        Some((i, 'k' | 'K')) => (s.get(..i), 1 << 10),
        Some((i, 'm' | 'M')) => (s.get(..i), 1 << 20),
        Some((i, 'g' | 'G')) => (s.get(..i), 1 << 30),
        _ => (Some(s), 1),
    };
    let digits = digits.filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
    digits
        .and_then(|d| d.parse::<usize>().ok())
        .and_then(|n| n.checked_mul(factor))
        .ok_or_else(invalid)
}

// ---------------------------------------------------------------------------
// 3. Conflits entre serveurs
// ---------------------------------------------------------------------------

/// Garde les serveurs dans l'ordre, en écartant ceux qui entrent en conflit
/// avec un serveur déjà retenu sur le même `host:port`.
fn remove_conflicts(
    servers: Vec<ServerConfig>,
    warnings: &mut Vec<Diagnostic>,
) -> Vec<ServerConfig> {
    let mut kept: Vec<ServerConfig> = Vec::new();
    for server in servers {
        match kept.iter().find_map(|k| conflict(k, &server)) {
            Some(reason) => warnings.push(diag(
                server.line,
                format!("server #{} ignoré : {reason}", server.number),
            )),
            None => kept.push(server),
        }
    }
    kept
}

/// Pourquoi `new` ne peut pas cohabiter avec `old` (déclaré avant), s'il y a conflit.
fn conflict(old: &ServerConfig, new: &ServerConfig) -> Option<String> {
    if old.host != new.host {
        return None;
    }
    let port = new.ports.iter().find(|p| old.ports.contains(p))?;
    let names = if old.server_names.is_empty() && new.server_names.is_empty() {
        "tous deux sans server_name".to_string()
    } else {
        let shared = new
            .server_names
            .iter()
            .find(|n| old.server_names.iter().any(|o| o.eq_ignore_ascii_case(n)))?;
        format!("avec le même server_name '{shared}'")
    };
    Some(format!(
        "{}:{port} déjà utilisé par le server #{} (ligne {}), {names}",
        new.host, old.number, old.line
    ))
}

// ---------------------------------------------------------------------------
// Utilitaires
// ---------------------------------------------------------------------------

/// Nom de la directive et ses arguments.
fn split(words: &[String]) -> (&str, &[String]) {
    match words {
        [name, args @ ..] => (name.as_str(), args),
        [] => ("", &[]),
    }
}

fn one<'a>(line: usize, name: &str, args: &'a [String]) -> Result<&'a str, Diagnostic> {
    match args {
        [arg] => Ok(arg),
        _ => Err(diag(line, format!("'{name}' attend exactement une valeur"))),
    }
}

fn at_least_one<'a>(
    line: usize,
    name: &str,
    args: &'a [String],
) -> Result<&'a [String], Diagnostic> {
    if args.is_empty() {
        Err(diag(line, format!("'{name}' attend au moins une valeur")))
    } else {
        Ok(args)
    }
}

fn set_once<T>(slot: &mut Option<T>, line: usize, name: &str, value: T) -> Result<(), Diagnostic> {
    if slot.is_some() {
        return Err(diag(line, format!("directive '{name}' en double")));
    }
    *slot = Some(value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(text: &str) -> Parsed {
        parse(text).unwrap()
    }

    fn fatal(text: &str) -> Diagnostic {
        parse(text).unwrap_err()
    }

    /// Message de l'unique bloc écarté.
    fn skipped(text: &str) -> String {
        let parsed = ok(text);
        let skipped: Vec<_> = parsed
            .warnings
            .iter()
            .filter(|w| w.msg.contains("ignoré"))
            .collect();
        assert_eq!(skipped.len(), 1, "{:?}", parsed.warnings);
        skipped[0].msg.clone()
    }

    const VALID: &str = "server {\n ports 9000\n route / { root . }\n}\n";

    #[test]
    fn full_example() {
        let parsed = ok("server {
            host 127.0.0.1
            ports 8080 8081
            server_name monsite.local
            error_page 404 500 ./www/errors/404.html
            client_body_size 10M
            route / { root ./www; methods GET; index index.html; autoindex off }
            route /upload/ {
                root ./www/uploads
                methods GET POST DELETE
                client_body_size 1k
            }
            route /ancien { redirect 302 /nouveau }
            route /cgi-bin { root ./cgi-bin; cgi .py /usr/bin/python3 }
            route /session { session on }
        }");
        let [s] = parsed.servers.as_slice() else {
            panic!()
        };
        assert_eq!(s.ports, vec![8080, 8081]);
        assert_eq!(s.server_names, vec!["monsite.local"]);
        assert_eq!(s.client_body_size, 10 << 20);
        assert_eq!(s.error_pages.len(), 2);
        assert_eq!(s.routes.len(), 5);
        assert!(s.routes[4].session);
        let upload = &s.routes[1];
        assert_eq!(upload.prefix, "/upload");
        assert_eq!(
            upload.methods,
            vec![Method::Get, Method::Post, Method::Delete]
        );
        assert_eq!(upload.client_body_size, Some(1024));
        let redirect = s.routes[2].redirect.as_ref().unwrap();
        assert_eq!(
            (redirect.status, redirect.location.as_str()),
            (Status::FOUND, "/nouveau")
        );
        assert_eq!(
            s.routes[3].cgi.get(".py"),
            Some(&PathBuf::from("/usr/bin/python3"))
        );
    }

    #[test]
    fn defaults() {
        let parsed = ok(VALID);
        let s = &parsed.servers[0];
        assert_eq!(s.host, Ipv4Addr::LOCALHOST);
        assert_eq!(s.client_body_size, DEFAULT_BODY_SIZE);
        assert!(s.server_names.is_empty());
        let r = &s.routes[0];
        assert_eq!(r.methods, vec![Method::Get]);
        assert!(!r.autoindex);
        assert!(!r.session);
        assert!(r.index.is_none());
    }

    #[test]
    fn syntax_errors_are_fatal() {
        assert_eq!(fatal("server {\n ports 80\n route / { root . }\n").line, 1);
        assert_eq!(fatal("server {\n ports 80\n}\n}").line, 4);
        assert!(fatal("ports 80").msg.contains("attendu 'server"));
        assert!(fatal("server\n{\n}").msg.contains("'{' inattendue"));
        assert_eq!(ok("").blocks, 0);
        assert!(fatal(&"server {".repeat(100)).msg.contains("imbriqués"));
    }

    #[test]
    fn invalid_server_is_skipped() {
        let text = format!("{VALID}server {{\n ports 9001\n rooot .\n route / {{ root . }}\n}}\n");
        let parsed = ok(&text);
        assert_eq!(parsed.servers.len(), 1);
        let w = parsed
            .warnings
            .iter()
            .find(|w| w.msg.contains("ignoré"))
            .unwrap();
        assert_eq!(w.line, 7);
        assert_eq!(w.msg, "server #2 ignoré : directive inconnue 'rooot'");
    }

    #[test]
    fn only_invalid_servers_leaves_none() {
        let parsed = ok("server { ports 0; route / { root . } }");
        assert!(parsed.servers.is_empty());
        assert_eq!(parsed.blocks, 1);
        assert_eq!(parsed.warnings.len(), 1);
    }

    #[test]
    fn validation_errors() {
        let cases = [
            ("ports 70000", "port invalide"),
            ("ports 80 80", "répété"),
            ("ports 80\n ports 81", "en double"),
            ("ports 80\n host 1.2.3", "host invalide"),
            ("ports 80\n client_body_size 10X", "taille invalide"),
            (
                "ports 80\n client_body_size 99999999999999999999G",
                "taille invalide",
            ),
            ("ports 80\n error_page 200 x", "code d'erreur"),
            (
                "ports 80\n route /x { methods GET }",
                "sans 'root' ni 'redirect'",
            ),
            (
                "ports 80\n route /x { root . ; methods FOO }",
                "méthode inconnue",
            ),
            (
                "ports 80\n route /x { root . ; autoindex yes }",
                "on ou off",
            ),
            (
                "ports 80\n route /x { redirect 200 /y }",
                "code de redirection",
            ),
            ("ports 80\n route x { root . }", "préfixe"),
            (
                "ports 80\n route /x { root . }\n route /x/ { root . }",
                "en double",
            ),
            ("ports 80\n route /x { root . ; location { } }", "inattendu"),
            ("ports 80", "aucune route"),
            ("route / { root . }", "'ports' manquante"),
        ];
        for (body, expected) in cases {
            let text = format!("{VALID}server {{\n {body}\n}}\n");
            let msg = skipped(&text);
            assert!(msg.contains(expected), "{body:?} -> {msg}");
        }
    }

    #[test]
    fn port_conflicts() {
        // Deux serveurs sans server_name sur le même host:port.
        let msg = skipped(&format!("{VALID}{VALID}"));
        assert!(msg.contains("server #2 ignoré"), "{msg}");
        assert!(msg.contains("127.0.0.1:9000"), "{msg}");

        // Même server_name.
        let a = "server { ports 9000 9001; server_name a.local; route / { root . } }\n";
        let b = "server { ports 9001; server_name A.LOCAL b.local; route / { root . } }\n";
        assert!(skipped(&format!("{a}{b}")).contains("même server_name"));

        // server_name différents : virtual hosts, autorisé.
        let c = "server { ports 9000; server_name c.local; route / { root . } }\n";
        let parsed = ok(&format!("{a}{c}{VALID}"));
        assert_eq!(parsed.servers.len(), 3);

        // Hôtes différents : pas de conflit.
        let d = "server { host 0.0.0.0; ports 9000; route / { root . } }\n";
        assert_eq!(ok(&format!("{VALID}{d}")).servers.len(), 2);
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size(1, "512").unwrap(), 512);
        assert_eq!(parse_size(1, "2k").unwrap(), 2048);
        assert_eq!(parse_size(1, "1G").unwrap(), 1 << 30);
        assert!(parse_size(1, "M").is_err());
        assert!(parse_size(1, "-1").is_err());
    }

    #[test]
    fn prefixes() {
        assert_eq!(parse_prefix(1, "/").unwrap(), "/");
        assert_eq!(parse_prefix(1, "//a//b/").unwrap(), "/a/b");
        assert!(parse_prefix(1, "/..").is_err());
    }
}
