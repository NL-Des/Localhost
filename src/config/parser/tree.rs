//! Étape 1 : tokens -> arbre de directives et de blocs.

use super::{Diagnostic, diag};
use crate::config::lexer::{Token, TokenKind};

/// Profondeur maximale d'imbrication acceptée par `build` (protège la pile).
/// Seuls `server { route { } }` sont valides ; au-delà, l'erreur est signalée
/// lors de la validation du serveur concerné.
pub(super) const MAX_DEPTH: usize = 8;

#[derive(Debug)]
pub(super) enum Node {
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
pub(super) fn build(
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
