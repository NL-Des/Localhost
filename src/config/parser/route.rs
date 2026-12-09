//! Validation d'un bloc `route`.

use std::collections::HashMap;
use std::path::PathBuf;

use super::args::{on_off, one, set_once, split};
use super::tree::Node;
use super::values::{parse_methods, parse_prefix, parse_redirect, parse_size};
use super::{Diagnostic, diag};
use crate::config::Route;
use crate::http::request::Method;

pub(super) fn route(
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
