// Journalisation des accès et des erreurs du serveur. (Logs en anglais)

use std::net::SocketAddrV4;

macro_rules! info {
    // Capture les arguments du terminal et les affiche dans la sortie standard.
    // C'est $($arg:tt)* qui capture les arguments du terminal.
    ($($arg:tt)*) => { println!($($arg)*) };
}

macro_rules! error {
    // De même ici, mais pour les erreurs.
    ($($arg:tt)*) => { eprintln!($($arg)*) };
}

pub(crate) use {error, info};

pub fn access(peer: SocketAddrV4, method: &str, target: &str, status: u16, elapsed: &str) {
    error!("{}", access_line(peer, method, target, status, elapsed));
}

fn access_line(
    peer: SocketAddrV4,
    method: &str,
    target: &str,
    status: u16,
    elapsed: &str,
) -> String {
    format!("{peer} {method} {target} -> {status} ({elapsed})")
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, SocketAddrV4};

    #[test]
    fn access_line_format() {
        let peer = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 53252);
        assert_eq!(
            super::access_line(peer, "POST", "/cgi-bin/form.py", 200, "34.1 ms"),
            "127.0.0.1:53252 POST /cgi-bin/form.py -> 200 (34.1 ms)"
        );
    }
}
