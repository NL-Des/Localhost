use super::*;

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
