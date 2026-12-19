use super::*;
use serde_json::{Value, json};
use std::net::{TcpStream, ToSocketAddrs};
use tungstenite::{
    Connector, Message, WebSocket, client::IntoClientRequest, client_tls_with_config,
    stream::MaybeTlsStream,
};

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;
#[derive(Serialize, Deserialize)]
struct Binding {
    local: String,
    stream: String,
    recording: String,
    origin: i64,
    uncertainty: u64,
}
#[derive(Deserialize)]
struct Ack {
    contiguous: Option<u64>,
    stream_id: String,
}
struct Link {
    ws: Socket,
    binding: Binding,
    ack: Ack,
}

fn read(ws: &mut Socket) -> Internal<Value> {
    loop {
        match ws.read()? {
            Message::Text(s) => return Ok(serde_json::from_str(&s)?),
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => return Err("unexpected response".into()),
        }
    }
}

fn connect(q: &Queue, p: &Packet) -> Internal<Link> {
    let cfg = &q.cfg;
    let mut req = cfg.endpoint.as_str().into_client_request()?;
    let host = req.uri().host().ok_or("host")?.trim_matches(['[', ']']);
    let port = req.uri().port_u16().unwrap_or(443);
    let timeout = Duration::from_secs(4);
    let tcp = (host, port)
        .to_socket_addrs()?
        .take(4)
        .find_map(|a| TcpStream::connect_timeout(&a, timeout).ok())
        .ok_or("connect")?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    req.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", cfg.token.as_str()).parse()?,
    );
    let settings = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(131072))
        .max_frame_size(Some(131072));
    let (mut ws, _) = client_tls_with_config(
        req,
        tcp,
        Some(settings),
        Some(Connector::Rustls(cfg.tls.clone())),
    )?;
    let old: Option<Binding> = q
        .get("binding")?
        .map(|v| serde_json::from_slice(&v))
        .transpose()?;
    let old = old.filter(|b| b.local == p.id);
    if old.is_none() && p.seq != 0 {
        return Err("missing binding".into());
    }
    let msg = json!({"format":{"version":1,"encoding":"s16le","sample_rate_hz":p.source.rate,
        "channels":p.source.channels,"max_payload_bytes":1048576},"conversion":p.source.conversion,
        "resume":old.as_ref().map(|v|v.stream.as_str())});
    let local = now();
    let start = Instant::now();
    ws.send(Message::Text(msg.to_string().into()))?;
    let reply = read(&mut ws)?;
    let ack: Ack = serde_json::from_value(reply["ack"].clone())?;
    let stream = reply["session"]["stream_id"].as_str().ok_or("stream")?;
    let recording = reply["session"]["recording_id"]
        .as_str()
        .ok_or("recording")?;
    // This client has at most one unconfirmed packet. On resume only
    // that packet could have committed before its response was lost.
    if ack.stream_id != stream || ack.contiguous.is_some_and(|n| old.is_none() || n > p.seq) {
        return Err("invalid ack".into());
    }
    let binding = if let Some(b) = old {
        if b.stream != stream || b.recording != recording {
            return Err("inconsistent resume".into());
        }
        b
    } else {
        let latency = start.elapsed().as_millis() as u64 / 2 + 1;
        let origin = reply["server_ms"]
            .as_i64()
            .ok_or("server clock")?
            .saturating_sub(latency as i64)
            .saturating_sub(local.saturating_sub(p.wall_ms));
        let b = Binding {
            local: p.id.clone(),
            stream: stream.into(),
            recording: recording.into(),
            origin,
            uncertainty: latency,
        };
        q.set("binding", &serde_json::to_vec(&b)?)?;
        b
    };
    Ok(Link { ws, binding, ack })
}

fn wire(p: &Packet, b: &Binding) -> Internal<Vec<u8>> {
    let count = p.pcm.len() as u64 / 2 / p.source.channels as u64;
    let sample_us = p.start * 1000000 / p.source.rate as u64;
    let timing = json!({"elapsed_us":p.elapsed_us,"server_ms":b.origin.saturating_add((p.elapsed_us/1000) as i64),
        "uncertainty_ms":b.uncertainty+p.elapsed_us.abs_diff(sample_us)/1000,"gap_us":p.elapsed_us.saturating_sub(sample_us)});
    let hdr = json!({"version":1,"stream_id":b.stream,"recording_id":b.recording,"sequence":p.seq,
        "media_type":"audio/pcm","encoding":"s16le","channels":p.source.channels,"sample_rate_hz":p.source.rate,
        "start_sample":p.start,"sample_count":count,"payload_bytes":p.pcm.len(),"timing":timing});
    let header = serde_json::to_vec(&hdr)?;
    let mut frame = (header.len() as u32).to_be_bytes().to_vec();
    frame.extend(header);
    frame.extend_from_slice(&p.pcm);
    Ok(frame)
}

fn transfer(q: &Queue, link: &mut Option<Link>, p: &Packet) -> Internal<String> {
    if link.as_ref().is_none_or(|l| l.binding.local != p.id) {
        *link = Some(connect(q, p)?);
    }
    let l = link.as_mut().ok_or("connection")?;
    if l.ack.contiguous.is_none_or(|seq| p.seq > seq) {
        if l.ack.contiguous.map_or(0, |n| n + 1) != p.seq {
            return Err("missing local range".into());
        }
        l.ws.send(Message::Binary(wire(p, &l.binding)?.into()))?;
        l.ack = serde_json::from_value(read(&mut l.ws)?["ack"].clone())?;
        if l.ack.stream_id != l.binding.stream || l.ack.contiguous != Some(p.seq) {
            return Err("uncommitted".into());
        }
    }
    Ok(l.binding.recording.clone())
}

pub(super) fn pump(q: &mut Queue, state: &Shared, ready: mpsc::Receiver<()>) {
    let mut link = None;
    let mut retry = 1;
    while !state.closed.load(SeqCst) {
        let (row, p) = match q.front() {
            Ok(Some(packet)) => packet,
            Ok(None) => {
                // Keep a connection warm across adjacent audio callbacks. A
                // stopped client releases the socket and sleeps until a write.
                if link.is_some() && ready.recv_timeout(Duration::from_secs(1)).is_ok() {
                    continue;
                }
                link = None;
                if ready.recv().is_err() {
                    return;
                }
                continue;
            }
            Err(_) => {
                *state.failure.lock().unwrap() = Some(CaptureError::Storage);
                return;
            }
        };
        match transfer(q, &mut link, &p) {
            Ok(recording) => {
                retry = 1;
                if q.remove(row).is_err() {
                    *state.failure.lock().unwrap() = Some(CaptureError::Storage);
                    return;
                }
                *state.recording.lock().unwrap() = Some(recording);
                state.offline.store(false, SeqCst);
                state.bytes.fetch_sub(p.pcm.len() as u64, SeqCst);
                state.acked.fetch_add(1, SeqCst);
            }
            Err(_) => {
                state.offline.store(true, SeqCst);
                link = None;
                for _ in 0..retry {
                    if state.closed.load(SeqCst) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                retry = (retry * 2).min(100);
            }
        }
    }
}

#[test]
fn replay_ignores_wall_jumps_and_exposes_drift_without_moving_samples() {
    let mut p = Packet {
        source: Source {
            device: "A".into(),
            rate: 24000,
            channels: 1,
            conversion: "PCM16".into(),
        },
        id: "session".into(),
        wall_ms: 12,
        elapsed_us: 1_042_000,
        seq: 50,
        start: 24000,
        pcm: vec![0; 960],
    };
    let b = Binding {
        local: p.id.clone(),
        stream: "stream".into(),
        recording: "recording".into(),
        origin: 9000,
        uncertainty: 3,
    };
    let frame = wire(&p, &b).unwrap();
    p.wall_ms = -5000000;
    assert_eq!(frame, wire(&p, &b).unwrap());
    let header: Value = serde_json::from_slice(&frame[4..frame.len() - 960]).unwrap();
    assert_eq!(header["start_sample"], 24000);
    assert_eq!(
        header["timing"],
        json!({"server_ms":10042,"elapsed_us":1042000,"uncertainty_ms":45,"gap_us":42000})
    );
}
