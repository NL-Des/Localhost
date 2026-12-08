//! Lexer : découpe le fichier en tokens (mots, `{`, `}`, fins de directive).
//!
//! Une directive se termine par une fin de ligne, un `;` ou une `}`.
//! `#` commence un commentaire jusqu'à la fin de la ligne.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    /// Suite de caractères sans espace ni caractère spécial.
    Word(String),
    /// `{`
    Open,
    /// `}`
    Close,
    /// Fin de ligne ou `;` : fin de la directive en cours.
    End,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    /// Ligne du fichier (à partir de 1), pour les messages d'erreur.
    pub line: usize,
}

/// Découpe `text` en tokens. Ne peut pas échouer : tout caractère est soit un
/// séparateur, soit un caractère spécial, soit une partie de mot.
pub fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut line = 1;
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        let kind = match c {
            '\n' => {
                let token = Token {
                    kind: TokenKind::End,
                    line,
                };
                tokens.push(token);
                line += 1;
                continue;
            }
            ';' => TokenKind::End,
            '{' => TokenKind::Open,
            '}' => TokenKind::Close,
            '#' => {
                // Commentaire : on saute jusqu'au `\n`, qui sera lu au tour suivant.
                while chars.next_if(|&c| c != '\n').is_some() {}
                continue;
            }
            c if c.is_whitespace() => continue,
            c => {
                let mut word = String::from(c);
                while let Some(c) = chars.next_if(|&c| !is_special(c)) {
                    word.push(c);
                }
                TokenKind::Word(word)
            }
        };
        tokens.push(Token { kind, line });
    }
    tokens
}

fn is_special(c: char) -> bool {
    c.is_whitespace() || matches!(c, ';' | '{' | '}' | '#')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<TokenKind> {
        tokenize(text).into_iter().map(|t| t.kind).collect()
    }

    fn word(s: &str) -> TokenKind {
        TokenKind::Word(s.to_string())
    }

    #[test]
    fn words_braces_and_ends() {
        use TokenKind::*;
        assert_eq!(
            kinds("server {\n  ports 80 81; host a # commentaire }\n}"),
            vec![
                word("server"),
                Open,
                End,
                word("ports"),
                word("80"),
                word("81"),
                End,
                word("host"),
                word("a"),
                End,
                Close
            ]
        );
    }

    #[test]
    fn line_numbers() {
        let tokens = tokenize("a\n\nb{");
        let lines: Vec<usize> = tokens.iter().map(|t| t.line).collect();
        assert_eq!(lines, vec![1, 1, 2, 3, 3]);
    }

    #[test]
    fn brace_glued_to_word() {
        use TokenKind::*;
        assert_eq!(
            kinds("route /x{}"),
            vec![word("route"), word("/x"), Open, Close]
        );
    }
}
