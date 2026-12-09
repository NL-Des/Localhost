//! Valeurs de directives : préfixe, méthodes, redirection, taille.

use super::args::at_least_one;
use super::{Diagnostic, diag};
use crate::config::Redirect;
use crate::http::request;
use crate::http::request::Method;
use crate::http::status::Status;

/// Préfixe normalisé (`/a//b/` → `/a/b`). Doit commencer par `/`.
pub(super) fn parse_prefix(line: usize, prefix: &str) -> Result<String, Diagnostic> {
    let invalid = || diag(line, format!("préfixe de route invalide '{prefix}'"));
    if !prefix.starts_with('/') {
        return Err(invalid());
    }
    let normalized = request::normalize(prefix).map_err(|_| invalid())?;
    let trimmed = normalized.trim_end_matches('/');
    Ok(if trimmed.is_empty() { "/" } else { trimmed }.to_string())
}

pub(super) fn parse_methods(line: usize, args: &[String]) -> Result<Vec<Method>, Diagnostic> {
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
pub(super) fn parse_redirect(line: usize, args: &[String]) -> Result<Redirect, Diagnostic> {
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

/// `1024`, `10K`, `10M`, `1G` (insensible à la casse).
pub(super) fn parse_size(line: usize, s: &str) -> Result<usize, Diagnostic> {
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
