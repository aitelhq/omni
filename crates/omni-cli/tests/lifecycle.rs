use std::{
    io::{Read, Write},
    net::TcpStream,
    process::{Child, Command},
    thread::sleep,
    time::Duration,
};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn standalone_lifecycle() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("omni home");
    let cmd = |op: &str| {
        let mut c = Command::new(
            std::env::var_os("OMNI_TEST_BINARY")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_omni").into()),
        );
        c.arg("--home").arg(&home).arg(op);
        c
    };
    assert!(cmd("init").status().unwrap().success());
    assert!(home.join("data/omni.db").is_file());
    std::fs::write(home.join("config.json"), r#"{"listen":"127.0.0.1:0"}"#).unwrap();
    for _ in 0..2 {
        let mut server = Process(cmd("server").spawn().unwrap());
        let mut addr = String::new();
        for _ in 0..200 {
            if let Ok(a) = std::fs::read_to_string(home.join("address"))
                && a.parse::<std::net::SocketAddr>().is_ok()
            {
                addr = a;
                break;
            }
            sleep(Duration::from_millis(25));
        }
        let mut socket = TcpStream::connect(&addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200") && response.ends_with("ok\n"));
        let status = cmd("status").output().unwrap();
        assert!(String::from_utf8_lossy(&status.stdout).contains(&addr));
        assert!(!cmd("server").output().unwrap().status.success());
        assert!(cmd("stop").status().unwrap().success());
        assert!(server.0.wait().unwrap().success());
        assert_eq!(
            String::from_utf8_lossy(&cmd("status").output().unwrap().stdout).trim(),
            "Stopped"
        );
    }
}
