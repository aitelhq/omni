use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Review(Child);
impl Drop for Review {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn loopback_session_separates_assets_upload_grants_and_review_access() {
    let tmp = tempfile::tempdir().unwrap();
    let key = tmp.path().join("key");
    let cli = |op: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_omni"));
        cmd.env("OMNI_KEY_FILE", &key)
            .arg("--home")
            .arg(tmp.path().join("home"))
            .arg(op);
        cmd
    };
    assert!(cli("init").status().unwrap().success());
    assert!(cli("keygen").arg(&key).status().unwrap().success());
    let file = tmp.path().join("upload");
    assert!(
        cli("pair")
            .args(["d", "--library", "demo", "--token-file"])
            .arg(&file)
            .status()
            .unwrap()
            .success()
    );
    let mut server = Review(
        cli("review")
            .args(["--library", "demo"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut url = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut url)
        .unwrap();
    let (addr, token) = url
        .trim()
        .strip_prefix("http://")
        .unwrap()
        .split_once("/#")
        .unwrap();
    assert!(addr.starts_with("127.0.0.1:"));
    assert_eq!(token.len(), 64);
    let get = |path: &str, host: &str, bearer: &str| {
        let mut tcp = TcpStream::connect(addr).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        write!(tcp,"GET {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {bearer}\r\nConnection: close\r\n\r\n").unwrap();
        let mut response = String::new();
        tcp.read_to_string(&mut response).unwrap();
        response
    };
    let page = get("/", addr, "");
    assert!(page.contains("Voice review") && !page.contains(token));
    let upload = std::fs::read_to_string(file).unwrap();
    for path in ["/api/groups", "/api/clip/unknown", "/api/peaks/unknown"] {
        assert!(get(path, addr, "").starts_with("HTTP/1.1 403"));
        assert!(get(path, addr, upload.trim()).starts_with("HTTP/1.1 403"));
        assert!(get(path, "example.org", token).starts_with("HTTP/1.1 403"));
    }
    assert!(get("/api/clip/unknown", addr, token).starts_with("HTTP/1.1 404"));
    let list = get("/api/groups", addr, token);
    assert!(list.starts_with("HTTP/1.1 200"));
    assert!(list.contains("cache-control: no-store"));
    assert!(list.contains(r#""library":"demo""#));
}
