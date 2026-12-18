use omni_storage::{
    capture::{Ack, new_key},
    spool::Spool,
};
use serde_json::{Value, json};
use std::{
    fs,
    net::TcpStream,
    path::Path,
    process::{Child, Command},
    sync::Arc,
    thread::sleep,
    time::Duration,
};
use tungstenite::{
    Connector, Message, WebSocket, client::IntoClientRequest, client_tls_with_config,
    stream::MaybeTlsStream,
};

type Ws = WebSocket<MaybeTlsStream<TcpStream>>;
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(mut cmd: Command, home: &Path, log: &Path) -> (Server, String) {
    let _ = fs::remove_file(home.join("address"));
    let output = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .unwrap();
    let mut server = Server(
        cmd.stdout(output.try_clone().unwrap())
            .stderr(output)
            .spawn()
            .unwrap(),
    );
    for _ in 0..300 {
        if server.0.try_wait().unwrap().is_some() {
            panic!("server failed: {}", fs::read_to_string(log).unwrap())
        }
        if let Ok(s) = fs::read_to_string(home.join("address"))
            && s.parse::<std::net::SocketAddr>().is_ok()
        {
            return (server, s);
        }
        sleep(Duration::from_millis(25));
    }
    panic!("not listening")
}

fn connect(
    addr: &str,
    tls: &Arc<rustls::ClientConfig>,
    token: &str,
    path: &str,
) -> Result<Ws, u16> {
    let mut req = format!(
        "wss://localhost:{}/{path}",
        addr.split(':').next_back().unwrap()
    )
    .into_client_request()
    .unwrap();
    req.headers_mut()
        .insert("Authorization", format!("Bearer {token}").parse().unwrap());
    let tcp = TcpStream::connect(addr).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    match client_tls_with_config(req, tcp, None, Some(Connector::Rustls(tls.clone()))) {
        Ok((ws, _)) => Ok(ws),
        Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r))) => {
            Err(r.status().as_u16())
        }
        Err(_) => panic!("TLS handshake failed"),
    }
}
fn hello(ws: &mut Ws, resume: &Value) {
    let msg = json!({"format":{"version":1,"sample_rate_hz":48000,"channels":1,"encoding":"s16le","max_payload_bytes":2048},"conversion":"none","resume":resume});
    ws.send(Message::Text(msg.to_string().into())).unwrap();
}
fn read(ws: &mut Ws) -> Value {
    serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
}
const PCM: &[u8] = b"synthetic-pcm-01";
fn frame(s: &Value, n: u64) -> Vec<u8> {
    let header=json!({"version":1,"recording_id":s["recording_id"],"stream_id":s["stream_id"],"media_type":"audio/pcm","encoding":"s16le","sample_rate_hz":48000,"channels":1,"sequence":n,"start_sample":8*n,"sample_count":8,"payload_bytes":16}).to_string();
    let mut buf = (header.len() as u32).to_be_bytes().to_vec();
    buf.extend(header.as_bytes());
    buf.extend(PCM);
    buf
}

#[test]
fn tls_replay_revocation_and_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let home = root.join("profile");
    let key = root.join("vault.key");
    let log = root.join("log");
    let cmd = |op: &str| {
        let mut c = Command::new(
            std::env::var_os("OMNI_TEST_BINARY")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_omni").into()),
        );
        c.arg("--home")
            .arg(&home)
            .arg(op)
            .env("OMNI_KEY_FILE", &key);
        c
    };
    assert!(cmd("keygen").arg(&key).status().unwrap().success());
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.cert.der().clone()).unwrap();
    // Exercise the same single compiled TLS provider as the server.
    #[allow(deprecated)]
    let tls = Arc::new(
        rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    );
    let pem = root.join("server.pem");
    let pk = root.join("tls.key");
    fs::write(&pem, cert.cert.pem()).unwrap();
    fs::write(&pk, cert.signing_key.serialize_pem()).unwrap();
    fs::write(
        home.join("config.json"),
        json!({"listen":"127.0.0.1:0","tls":{"certificate":pem,"private_key":pk}}).to_string(),
    )
    .unwrap();
    let pair = |id: &str| {
        let file = root.join(id);
        assert!(
            cmd("pair")
                .args([id, "--library", id, "--quota-bytes", "48", "--token-file"])
                .arg(&file)
                .status()
                .unwrap()
                .success()
        );
        fs::read_to_string(file).unwrap()
    };
    let token = pair("deviceA");
    let other = pair("deviceB");
    let (server, addr) = start(cmd("server"), &home, &log);
    for path in ["history", "playback"] {
        assert_eq!(connect(&addr, &tls, &token, path).err(), Some(404));
    }
    assert_eq!(
        connect(&addr, &tls, &"x".repeat(64), "v1/upload").err(),
        Some(401)
    );
    let mut ws = connect(&addr, &tls, &token, "v1/upload").unwrap();
    hello(&mut ws, &Value::Null);
    let s = read(&mut ws)["session"].clone();
    let id = &s["stream_id"];
    let q = root.join("pending.db");
    let local = root.join("client.key");
    new_key(&local).unwrap();
    let spool = || Spool::open(&q, &local, id.as_str().unwrap(), 1024).unwrap();
    let mut queue = spool();
    for n in 0..3 {
        queue.push(n, &frame(&s, n)).unwrap();
    }
    assert!(queue.push(3, &[1; 1024]).is_err());
    drop(queue);
    for n in [0, 2, 2] {
        ws.send(Message::Binary(frame(&s, n).into())).unwrap();
        let ack = read(&mut ws);
        assert_eq!(ack["ack"]["contiguous"], 0);
    }
    drop(server);
    drop(ws);
    let (_server, addr) = start(cmd("server"), &home, &log);
    let open = |t: &str| {
        let mut ws = connect(&addr, &tls, t, "v1/upload").unwrap();
        hello(&mut ws, id);
        ws
    };
    assert!(matches!(open(&other).read(), Ok(Message::Close(_))));
    let mut ws = open(&token);
    let ack = read(&mut ws);
    assert_eq!(ack["ack"]["missing"], json!([[1, 2]]));
    let mut parsed: Ack = serde_json::from_value(ack["ack"].clone()).unwrap();
    let mut queue = spool();
    let real = std::mem::replace(&mut parsed.stream_id, "wrong".into());
    assert!(queue.replay(&parsed).is_err());
    parsed.stream_id = real;
    let empty = root.join("empty.db");
    let mut lost = Spool::open(&empty, &local, id.as_str().unwrap(), 1024).unwrap();
    assert!(lost.replay(&parsed).is_err());
    let (seq, wire) = queue.replay(&parsed).unwrap().unwrap();
    assert_eq!(seq, 1);
    ws.send(Message::Binary(wire.into())).unwrap();
    let ack = read(&mut ws);
    assert_eq!(ack["ack"]["contiguous"], 2);
    assert!(
        queue
            .replay(&serde_json::from_value(ack["ack"].clone()).unwrap())
            .unwrap()
            .is_none()
    );
    for mut invalid in [frame(&s, 1), frame(&s, 3)] {
        if invalid == frame(&s, 1) {
            *invalid.last_mut().unwrap() = 0
        }
        ws.send(Message::Binary(invalid.into())).unwrap();
        assert!(matches!(ws.read(), Ok(Message::Close(_))));
        ws = open(&token);
        assert_eq!(read(&mut ws)["ack"]["contiguous"], 2);
    }
    let mut bad = connect(&addr, &tls, &other, "v1/upload").unwrap();
    bad.send(Message::Text(
        "private-transcript voice-vector synthetic-pcm-01".into(),
    ))
    .unwrap();
    assert!(matches!(bad.read(), Ok(Message::Close(_))));
    assert!(cmd("revoke").arg("deviceA").status().unwrap().success());
    assert!(matches!(ws.read(), Ok(Message::Close(_))));
    assert_eq!(connect(&addr, &tls, &token, "v1/upload").err(), Some(401));
    let archive = root.join("archive.db");
    assert!(
        !cmd("backup")
            .arg(&archive)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(cmd("stop").status().unwrap().success());
    assert!(cmd("backup").arg(&archive).status().unwrap().success());
    let policy = root.join("policy");
    assert!(
        cmd("recovery-policy")
            .arg(&policy)
            .status()
            .unwrap()
            .success()
    );
    let restore = root.join("restored");
    let mut copy = Command::new(
        std::env::var_os("OMNI_TEST_BINARY").unwrap_or_else(|| env!("CARGO_BIN_EXE_omni").into()),
    );
    copy.arg("--home")
        .arg(&restore)
        .arg("restore")
        .arg("--policy")
        .arg(&policy)
        .arg(&archive);
    assert!(
        !copy
            .env("OMNI_KEY_FILE", &local)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(copy.env("OMNI_KEY_FILE", &key).status().unwrap().success());
    let db = omni_storage::capture::Vault::open(&restore.join("data/capture.db"), &key).unwrap();
    assert!(db.authorize(&other).is_err());
    for path in [archive, q, home.join("data/capture.db"), log] {
        let bytes = fs::read(path).unwrap();
        for marker in [
            &token[..],
            &other,
            "synthetic-pcm-01",
            "private-transcript",
            "voice-vector",
            "SQLite format 3",
        ] {
            assert!(!bytes.windows(marker.len()).any(|s| s == marker.as_bytes()));
        }
    }
}
