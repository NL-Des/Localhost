//! Directive `error_page` d'un bloc `server`.

use std::collections::HashMap;
use std::path::PathBuf;

use super::{Diagnostic, diag};

/// `error_page 404 [500 …] ./chemin.html`
pub(super) fn add_error_pages(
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
