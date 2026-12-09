//! Parser : tokens -> arbre de blocs -> `ServerConfig` validés.
//!
//! 1. `build` assemble les tokens en un arbre de directives et de blocs.
//!    Une erreur ici (accolade manquante, `}` en trop…) est **fatale**.
//! 2. Chaque bloc `server` est validé séparément. Une erreur n'écarte que ce
//!    bloc : elle devient un avertissement et les autres serveurs démarrent.
//! 3. Les conflits entre serveurs (même `host:port` et même `server_name`,
//!    ou tous deux sans `server_name`) écartent le bloc déclaré en second.

mod args;
mod error_pages;
mod listen;
mod route;
mod server;
#[cfg(test)]
mod tests;
mod tree;
mod values;

use super::lexer;
use crate::config::ServerConfig;
use listen::remove_conflicts;
use server::server;
use tree::{Node, build};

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
