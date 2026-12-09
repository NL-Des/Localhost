//! Utilitaires : nom de directive, nombre d'arguments, valeurs uniques.

use super::{Diagnostic, diag};

/// Nom de la directive et ses arguments.
pub(super) fn split(words: &[String]) -> (&str, &[String]) {
    match words {
        [name, args @ ..] => (name.as_str(), args),
        [] => ("", &[]),
    }
}

pub(super) fn one<'a>(line: usize, name: &str, args: &'a [String]) -> Result<&'a str, Diagnostic> {
    match args {
        [arg] => Ok(arg),
        _ => Err(diag(line, format!("'{name}' attend exactement une valeur"))),
    }
}

pub(super) fn at_least_one<'a>(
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

pub(super) fn set_once<T>(
    slot: &mut Option<T>,
    line: usize,
    name: &str,
    value: T,
) -> Result<(), Diagnostic> {
    if slot.is_some() {
        return Err(diag(line, format!("directive '{name}' en double")));
    }
    *slot = Some(value);
    Ok(())
}

/// `on` / `off` (autoindex, session).
pub(super) fn on_off(line: usize, name: &str, args: &[String]) -> Result<bool, Diagnostic> {
    match one(line, name, args)? {
        "on" => Ok(true),
        "off" => Ok(false),
        other => Err(diag(
            line,
            format!("{name} attend on ou off, pas '{other}'"),
        )),
    }
}
