//! The server commits sequence zero, then loses the response. A second
//! connection must resume at one without transmitting the first payload again.
use super::*;
use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use std::net::TcpListener;
use tungstenite::Message;

#[test]
fn lost_ack_reconnect_skips_committed_audio_and_keeps_the_clock_anchor() {
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let root = tempfile::tempdir().unwrap();
    let settings = Settings {
        directory: root.path().display().to_string(),
        endpoint: format!("wss://{address}/v1/upload"),
        token: "3".repeat(64),
        ca_pem: cert.cert.pem(),
        capacity: 4096,
    };
    let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
    // Match the single TLS provider compiled into the capture client.
    #[allow(deprecated)]
    let tls = Arc::new(
        ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert.cert.der().clone()], key.into())
            .unwrap(),
    );
    listener.set_nonblocking(true).unwrap();
    let peer = thread::spawn(move || {
        let mut origin = None;
        let stream = "4".repeat(64);
        let recording = "5".repeat(64);
        // A future cursor must never discard a packet we have not sent.
        for (attempt, seq) in [0_u64, 1, 1, 1, 2].into_iter().enumerate() {
            let start = Instant::now();
            let tcp = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(start.elapsed() < Duration::from_secs(10));
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            tcp.set_nonblocking(false).unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
            let socket = StreamOwned::new(ServerConnection::new(tls.clone()).unwrap(), tcp);
            let mut ws = tungstenite::accept(socket).unwrap();
            let offer: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(
                offer["resume"],
                if seq == 0 { Value::Null } else { json!(stream) }
            );
            let cursor = if attempt == 2 {
                Some(2)
            } else {
                seq.checked_sub(1)
            };
            let ack = json!({"stream_id":stream,"contiguous":cursor});
            let response = json!({"ack":ack,"session":{"stream_id":stream,"recording_id":recording},"server_ms":1000+seq*90000});
            ws.send(Message::Text(response.to_string().into())).unwrap();
            if attempt == 2 {
                assert!(ws.read().is_err(), "expected invalid resume to disconnect");
                continue;
            }
            let Message::Binary(data) = ws.read().unwrap() else {
                panic!("expected PCM")
            };
            let size = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
            let header: Value = serde_json::from_slice(&data[4..4 + size]).unwrap();
            assert_eq!(header["sequence"], seq);
            assert_eq!(header["start_sample"], 480 * seq);
            assert_eq!(&data[4 + size..], &[seq as u8; 960]);
            let timing = &header["timing"];
            let anchor = timing["server_ms"].as_i64().unwrap()
                - timing["elapsed_us"].as_i64().unwrap() / 1000;
            assert_eq!(*origin.get_or_insert(anchor), anchor);
            if seq == 0 {
                continue;
            }
            let committed = if attempt == 1 { 2 } else { seq };
            let reply = json!({"ack":{"stream_id":stream,"contiguous":committed}});
            ws.send(Message::Text(reply.to_string().into())).unwrap();
        }
    });
    let client = Capture::new(settings).unwrap();
    client
        .start(Source {
            device: "virtual".into(),
            rate: 24000,
            channels: 1,
            conversion: "PCM16".into(),
        })
        .unwrap();
    client.push(vec![0; 960]).unwrap();
    client.push(vec![1; 960]).unwrap();
    // Let the uploader drain and close its idle socket. A later write must
    // wake the same client and resume the stream without polling.
    for _ in 0..500 {
        if client.status().acknowledged == 2 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(client.status().acknowledged, 2);
    thread::sleep(Duration::from_millis(1200));
    client.push(vec![2; 960]).unwrap();
    client.stop();
    peer.join().unwrap();
    for _ in 0..200 {
        if client.status().acknowledged == 3 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    client.shutdown();
    let state = client.status();
    assert_eq!(
        (state.acknowledged, state.pending_bytes, state.lost_us),
        (3, 0, 0)
    );
}
