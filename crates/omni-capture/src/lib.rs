//! One device profile per client. Native audio callbacks only enqueue bounded packets.
mod queue;
mod uplink;
use queue::Queue;
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;
uniffi::setup_scaffolding!();

#[derive(Debug, Clone, Copy, uniffi::Error, thiserror::Error)]
pub enum CaptureError {
    #[error("invalid capture configuration")]
    Configuration,
    #[error("storage failure or wrong profile")]
    Storage,
    #[error("capture is not active")]
    Inactive,
    #[error("invalid PCM input")]
    Format,
    #[error("queue full, capture interrupted")]
    Overflow,
    #[error("network unavailable")]
    Offline,
}

type Result<T> = std::result::Result<T, CaptureError>;
type Internal<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(uniffi::Record, Clone, Serialize, Deserialize)]
pub struct Source {
    pub device: String,
    pub rate: u32,
    pub channels: u16,
    pub conversion: String,
}
#[derive(uniffi::Record)]
pub struct Settings {
    pub directory: String,
    pub endpoint: String,
    pub token: String,
    pub ca_pem: String,
    pub capacity: u64,
}
struct Config {
    db: PathBuf,
    endpoint: String,
    token: Zeroizing<String>,
    tls: Arc<rustls::ClientConfig>,
    capacity: u64,
    cipher: ring::aead::LessSafeKey,
    _lock: std::fs::File,
}

#[derive(uniffi::Record, Debug)]
pub struct Status {
    pub active: bool,
    pub queued: u64,
    pub pending_bytes: u64,
    pub acknowledged: u64,
    pub lost_us: u64,
    pub offline: bool,
    pub failure: Option<CaptureError>,
    pub recording: Option<String>,
}
#[derive(Default)]
struct Shared {
    queued: AtomicU64,
    bytes: AtomicU64,
    acked: AtomicU64,
    lost: AtomicU64,
    offline: AtomicBool,
    recording: Mutex<Option<String>>,
    failure: Mutex<Option<CaptureError>>,
    closed: AtomicBool,
}

struct Run {
    source: Source,
    id: String,
    start: Instant,
    wall_ms: i64,
    samples: u64,
    seq: u64,
}

#[derive(Serialize, Deserialize)]
struct Packet {
    source: Source,
    id: String,
    wall_ms: i64,
    elapsed_us: u64,
    seq: u64,
    start: u64,
    pcm: Vec<u8>,
}
impl Packet {
    fn duration(&self) -> u64 {
        self.pcm.len() as u64 * 500000 / self.source.channels as u64 / self.source.rate as u64
    }
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[derive(uniffi::Object)]
pub struct Capture {
    run: Mutex<Option<Run>>,
    state: Arc<Shared>,
    tx: Mutex<Option<mpsc::SyncSender<Packet>>>,
    writer: Mutex<Option<thread::JoinHandle<()>>>,
    wake: mpsc::SyncSender<()>,
}

#[uniffi::export]
impl Capture {
    #[uniffi::constructor]
    pub fn new(settings: Settings) -> Result<Arc<Self>> {
        let cfg = Arc::new(Config::open(settings)?);
        let state = Arc::new(Shared::default());
        let mut db = Queue::open(cfg.clone()).map_err(|_| CaptureError::Storage)?;
        let mut upload = Queue::open(cfg).map_err(|_| CaptureError::Storage)?;
        state
            .bytes
            .store(db.bytes().map_err(|_| CaptureError::Storage)?, SeqCst);
        let (tx, rx) = mpsc::sync_channel::<Packet>(64);
        let shared = state.clone();
        // Coalesce writes without polling SQLite while the microphone is idle.
        let (wake, ready) = mpsc::sync_channel(1);
        let committed = wake.clone();
        let writer = thread::spawn(move || {
            for packet in rx {
                shared.bytes.fetch_add(packet.pcm.len() as u64, SeqCst);
                let result = if shared.failure.lock().unwrap().is_some() {
                    Err(CaptureError::Overflow)
                } else {
                    db.push(&packet)
                };
                if let Err(e) = result {
                    shared.bytes.fetch_sub(packet.pcm.len() as u64, SeqCst);
                    shared.lost.fetch_add(packet.duration(), SeqCst);
                    shared.failure.lock().unwrap().get_or_insert(e);
                } else {
                    let _ = committed.try_send(());
                }
                shared.queued.fetch_sub(1, SeqCst);
            }
        });
        let shared = state.clone();
        thread::spawn(move || uplink::pump(&mut upload, &shared, ready));
        Ok(Arc::new(Self {
            run: Mutex::new(None),
            state,
            tx: Mutex::new(Some(tx)),
            writer: Mutex::new(Some(writer)),
            wake,
        }))
    }

    /// Start a fresh stream for every route or resumed session.
    pub fn start(&self, source: Source) -> Result<()> {
        if source.device.trim().is_empty()
            || source.device.len() > 512
            || source.conversion.trim().is_empty()
            || source.conversion.len() > 128
            || !(1..=384000).contains(&source.rate)
            || !(1..=32).contains(&source.channels)
        {
            return Err(CaptureError::Format);
        }
        let mut run = self.run.lock().unwrap();
        if run.is_some() || self.state.closed.load(SeqCst) {
            return Err(CaptureError::Inactive);
        }
        if let Some(fail) = *self.state.failure.lock().unwrap() {
            return Err(fail);
        }
        *run = Some(Run {
            source,
            id: hex::encode(queue::nonce().map_err(|_| CaptureError::Storage)?),
            start: Instant::now(),
            wall_ms: now(),
            samples: 0,
            seq: 0,
        });
        Ok(())
    }

    pub fn push(&self, pcm: Vec<u8>) -> Result<()> {
        let mut guard = self.run.lock().unwrap();
        if let Some(e) = *self.state.failure.lock().unwrap() {
            return Err(e);
        }
        let r = guard.as_mut().ok_or(CaptureError::Inactive)?;
        let stride = r.source.channels as usize * 2;
        if pcm.is_empty() || pcm.len() > 1048576 || !pcm.len().is_multiple_of(stride) {
            return Err(CaptureError::Format);
        }
        let count = (pcm.len() / stride) as u64;
        let packet = Packet {
            source: r.source.clone(),
            id: r.id.clone(),
            wall_ms: r.wall_ms,
            seq: r.seq,
            start: r.samples,
            elapsed_us: (r.start.elapsed().as_micros() as u64)
                .saturating_sub(count * 1000000 / r.source.rate as u64),
            pcm,
        };
        let tx = self.tx.lock().unwrap();
        let tx = tx.as_ref().ok_or(CaptureError::Inactive)?;
        self.state.queued.fetch_add(1, SeqCst);
        if tx.try_send(packet).is_err() {
            self.state.queued.fetch_sub(1, SeqCst);
            self.state
                .lost
                .fetch_add(count * 1000000 / r.source.rate as u64, SeqCst);
            *guard = None;
            return Err(CaptureError::Overflow);
        }
        r.samples += count;
        r.seq += 1;
        Ok(())
    }
    pub fn pause(&self) {
        self.run.lock().unwrap().take();
    }
    pub fn resume(&self, source: Source) -> Result<()> {
        self.start(source)
    }
    pub fn stop(&self) {
        self.pause();
    }
    pub fn status(&self) -> Status {
        let s = &self.state;
        let running = self.run.lock().unwrap().is_some();
        let failure = *s.failure.lock().unwrap();
        Status {
            active: running && failure.is_none(),
            queued: s.queued.load(SeqCst),
            pending_bytes: s.bytes.load(SeqCst),
            acknowledged: s.acked.load(SeqCst),
            lost_us: s.lost.load(SeqCst),
            offline: s.offline.load(SeqCst),
            failure,
            recording: s.recording.lock().unwrap().clone(),
        }
    }
    pub fn shutdown(&self) {
        self.state.closed.store(true, SeqCst);
        let _ = self.wake.try_send(());
        self.stop();
        self.tx.lock().unwrap().take();
        if let Some(writer) = self.writer.lock().unwrap().take() {
            let _ = writer.join();
        }
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[test]
fn offline_restart_keeps_only_unacknowledged_data_and_reports_overflow() {
    let dir = tempfile::tempdir().unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let settings = |key: &str| Settings {
        directory: dir.path().display().to_string(),
        endpoint: "wss://127.0.0.1:0/v1/upload".into(),
        token: key.repeat(64),
        ca_pem: cert.cert.pem(),
        capacity: 1920,
    };
    let client = Capture::new(settings("a")).unwrap();
    let source = Source {
        device: "sensitive route".into(),
        rate: 24000,
        channels: 1,
        conversion: "PCM16".into(),
    };
    client.start(source.clone()).unwrap();
    client.push(vec![42; 960]).unwrap();
    client.pause();
    assert!(client.push(vec![42; 960]).is_err());
    client
        .resume(Source {
            device: "B".into(),
            rate: 48000,
            channels: 2,
            ..source
        })
        .unwrap();
    client.push(vec![43; 960]).unwrap();
    client.push(vec![44; 960]).unwrap();
    client.shutdown();
    let s = client.status();
    assert_eq!((s.lost_us, s.pending_bytes), (5000, 1920));
    assert!(matches!(s.failure, Some(CaptureError::Overflow)));
    drop(client);
    let mut config = None;
    for _ in 0..100 {
        if let Ok(c) = Config::open(settings("a")) {
            config = Some(c);
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let db = Queue::open(Arc::new(config.unwrap())).unwrap();
    let (row, first) = db.front().unwrap().unwrap();
    assert_eq!(first.pcm, vec![42; 960]);
    db.remove(row).unwrap();
    assert_eq!(db.bytes().unwrap(), 960);
    drop(db);
    let disk = std::fs::read(dir.path().join("pending.db")).unwrap();
    assert!(!disk.windows(64).any(|v| v == [43; 64]));
    assert!(Queue::open(Arc::new(Config::open(settings("b")).unwrap())).is_err());
    let db = Queue::open(Arc::new(Config::open(settings("a")).unwrap())).unwrap();
    let (row, next) = db.front().unwrap().unwrap();
    assert_ne!(first.id, next.id);
    assert_eq!((first.source.rate, first.source.channels), (24000, 1));
    assert_eq!((next.source.rate, next.source.channels), (48000, 2));
    assert_eq!((next.start, next.seq, next.pcm), (0, 0, vec![43; 960]));
    db.remove(row).unwrap();
    assert_eq!(db.bytes().unwrap(), 0);
}

#[cfg(test)]
mod reconnect;
