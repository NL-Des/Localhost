use std::fs;

use super::save::{MAX_NAME, sanitize, save};

#[test]
fn sanitizing() {
    assert_eq!(sanitize("photo.png").as_deref(), Some("photo.png"));
    assert_eq!(sanitize("../../etc/passwd").as_deref(), Some("passwd"));
    assert_eq!(
        sanitize("C:\\Users\\x\\a b.txt").as_deref(),
        Some("a b.txt")
    );
    assert_eq!(sanitize(".."), None);
    assert_eq!(sanitize("/"), None);
    assert_eq!(sanitize(".bashrc").as_deref(), Some("bashrc"));
    assert_eq!(sanitize("a\nb?.txt").as_deref(), Some("a_b_.txt"));
    assert!(sanitize(&"é".repeat(300)).unwrap().len() <= MAX_NAME);
}

#[test]
fn save_never_overwrites() {
    let dir = std::env::temp_dir().join(format!("localhost-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    assert_eq!(save(&dir, "f.txt", b"1").unwrap(), "f.txt");
    assert_eq!(save(&dir, "f.txt", b"2").unwrap(), "f-1.txt");
    assert_eq!(save(&dir, "noext", b"3").unwrap(), "noext");
    assert_eq!(save(&dir, "noext", b"4").unwrap(), "noext-1");
    assert_eq!(fs::read(dir.join("f-1.txt")).unwrap(), b"2");
    fs::remove_dir_all(&dir).unwrap();
}
