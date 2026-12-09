use super::cookie::parse_cookies;
use super::*;

#[test]
fn cookies() {
    let h = "a=b; session_id=abc ;c=\"d\"; flag; =x";
    let all: Vec<_> = parse_cookies(h).collect();
    assert_eq!(all, vec![("a", "b"), ("session_id", "abc"), ("c", "d")]);
    assert_eq!(cookie(h, "session_id"), Some("abc"));
    assert_eq!(cookie(h, "absent"), None);
}

#[test]
fn reuse_and_create() {
    let mut s = Sessions::new(Duration::from_secs(60));
    let now = Instant::now();
    let (id, session, created) = s.get_or_create(None, now).unwrap();
    assert!(created);
    assert_eq!(id.len(), 2 * ID_BYTES);
    session.data.insert("k".into(), "v".into());

    let header = format!("x=1; {COOKIE_NAME}={id}");
    let (again, session, created) = s.get_or_create(Some(&header), now).unwrap();
    assert!(!created);
    assert_eq!(again, id);
    assert_eq!(session.data.get("k").map(String::as_str), Some("v"));

    // Identifiant inconnu (forgé) : nouvelle session.
    let (other, _, created) = s.get_or_create(Some("session_id=forged"), now).unwrap();
    assert!(created);
    assert_ne!(other, id);
    assert_eq!(s.len(), 2);
}

#[test]
fn expiration() {
    let ttl = Duration::from_secs(10);
    let mut s = Sessions::new(ttl);
    let t0 = Instant::now();
    let (id, _, _) = s.get_or_create(None, t0).unwrap();
    let header = format!("{COOKIE_NAME}={id}");

    // Encore valide juste avant le TTL, et l'usage repousse l'échéance.
    let t1 = t0 + Duration::from_secs(9);
    assert!(!s.get_or_create(Some(&header), t1).unwrap().2);
    assert_eq!(s.expire(t1 + Duration::from_secs(9)), 0);
    assert_eq!(s.expire(t1 + ttl), 1);
    assert_eq!(s.len(), 0);
    // Cookie d'une session expirée : nouvelle session.
    assert!(s.get_or_create(Some(&header), t1 + ttl).unwrap().2);
}

#[test]
fn bounded() {
    let mut s = Sessions::new(Duration::from_secs(60));
    let now = Instant::now();
    for _ in 0..MAX_SESSIONS + 5 {
        s.get_or_create(None, now).unwrap();
    }
    assert_eq!(s.len(), MAX_SESSIONS);
}
