use super::*;
use crate::config::parser;
use std::fs;

#[test]
fn script_and_path_info() {
    let dir = std::env::temp_dir().join(format!("localhost-cgi-{}", std::process::id()));
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(dir.join("sub/a.py"), "").unwrap();
    fs::write(dir.join("b.txt"), "").unwrap();
    let conf = format!(
        "server {{ ports 9000; route /cgi {{ root {}; cgi .py /usr/bin/python3 }} }}",
        dir.display()
    );
    let servers = parser::parse(&conf).unwrap().servers;
    let route = &servers[0].routes[0];
    let root = route.root.clone().unwrap();

    let s = find_script(route, &root, "/sub/a.py/x/y").unwrap();
    assert_eq!(s.script_name, "/cgi/sub/a.py");
    assert_eq!(s.path_info, "/x/y");
    let s = find_script(route, &root, "/sub/a.py").unwrap();
    assert_eq!(s.path_info, "");
    assert!(find_script(route, &root, "/b.txt").is_none());
    assert!(find_script(route, &root, "/absent.py").is_none());
    assert!(find_script(route, &root, "/sub/").is_none());
    fs::remove_dir_all(&dir).unwrap();
}
