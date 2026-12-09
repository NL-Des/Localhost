//! Variables d'environnement passées au script.

use std::path::Path;

use super::{Client, Script};
use crate::config::ServerConfig;
use crate::http::request::{Request, Version};
use crate::http::response::SERVER_NAME;

/// Variables CGI/1.1 (RFC 3875 §4.1) + un `HTTP_*` par en-tête reçu.
pub(super) fn environment(
    request: &Request,
    root: &Path,
    path: &Path,
    script: &Script,
    server: &ServerConfig,
    client: Client,
) -> Vec<(String, String)> {
    let protocol = match request.version {
        Version::Http10 => "HTTP/1.0",
        Version::Http11 => "HTTP/1.1",
    };
    let server_name = request
        .header("host")
        .map(|h| h.split(':').next().unwrap_or_default().to_string())
        .filter(|h| !h.is_empty())
        .or_else(|| server.server_names.first().cloned())
        .unwrap_or_else(|| client.local.ip().to_string());

    let mut env: Vec<(String, String)> = vec![
        ("GATEWAY_INTERFACE".into(), "CGI/1.1".into()),
        ("SERVER_SOFTWARE".into(), SERVER_NAME.into()),
        ("SERVER_PROTOCOL".into(), protocol.into()),
        ("SERVER_NAME".into(), server_name),
        ("SERVER_PORT".into(), client.local.port().to_string()),
        ("REMOTE_ADDR".into(), client.peer.ip().to_string()),
        ("REMOTE_PORT".into(), client.peer.port().to_string()),
        ("REQUEST_METHOD".into(), request.method.as_str().into()),
        ("REQUEST_URI".into(), request.target.clone()),
        ("QUERY_STRING".into(), request.query.clone()),
        ("SCRIPT_NAME".into(), script.script_name.clone()),
        ("SCRIPT_FILENAME".into(), path.display().to_string()),
        ("PATH_INFO".into(), script.path_info.clone()),
        ("DOCUMENT_ROOT".into(), root.display().to_string()),
        // php-cgi refuse de s'exécuter sans cette variable.
        ("REDIRECT_STATUS".into(), "200".into()),
        ("PATH".into(), "/usr/local/bin:/usr/bin:/bin".into()),
    ];
    if !script.path_info.is_empty() {
        let translated = root.join(script.path_info.trim_start_matches('/'));
        env.push(("PATH_TRANSLATED".into(), translated.display().to_string()));
    }
    if !request.body.is_empty() {
        env.push(("CONTENT_LENGTH".into(), request.body.len().to_string()));
    }
    if let Some(content_type) = request.header("content-type") {
        env.push(("CONTENT_TYPE".into(), content_type.into()));
    }

    for (name, value) in &request.headers {
        if name == "content-type" || name == "content-length" {
            continue;
        }
        let key = format!("HTTP_{}", name.to_ascii_uppercase().replace('-', "_"));
        // En-tête répété : valeurs jointes (`; ` pour Cookie, `, ` sinon).
        if let Some((_, existing)) = env.iter_mut().find(|(k, _)| *k == key) {
            existing.push_str(if name == "cookie" { "; " } else { ", " });
            existing.push_str(value);
        } else {
            env.push((key, value.clone()));
        }
    }
    env
}
