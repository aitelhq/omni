use super::*;
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    hkdf,
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{Connection, OptionalExtension, params};

pub fn nonce() -> Internal<[u8; 12]> {
    let mut bytes = [0u8; 12];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "randomness unavailable")?;
    Ok(bytes)
}

impl Config {
    pub fn open(s: Settings) -> Result<Self> {
        use CaptureError::{Configuration, Storage};
        if !s.endpoint.starts_with("wss://")
            || !s.endpoint.ends_with("/v1/upload")
            || s.endpoint.contains(['?', '#', '@'])
            || s.token.len() != 64
            || !s.token.bytes().all(|b| b.is_ascii_hexdigit())
            || s.capacity == 0
            || s.capacity > i64::MAX as u64
        {
            return Err(Configuration);
        }
        let mut roots = rustls::RootCertStore::empty();
        for c in rustls_pemfile::certs(&mut s.ca_pem.as_bytes()) {
            roots
                .add(c.map_err(|_| Configuration)?)
                .map_err(|_| Configuration)?;
        }
        if roots.is_empty() {
            return Err(Configuration);
        }
        #[allow(deprecated)]
        let tls = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let dir = PathBuf::from(s.directory);
        std::fs::create_dir_all(&dir).map_err(|_| Storage)?;
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("client.lock"))
            .map_err(|_| Storage)?;
        #[cfg(target_os = "android")]
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| Storage)?;
        #[cfg(not(target_os = "android"))]
        lock.try_lock().map_err(|_| Storage)?;
        let token = Zeroizing::new(s.token);
        let secret =
            hkdf::Salt::new(hkdf::HKDF_SHA256, b"omni-client-v1").extract(token.as_bytes());
        let mut key = Zeroizing::new([0u8; 32]);
        secret
            .expand(&[s.endpoint.as_bytes()], hkdf::HKDF_SHA256)
            .map_err(|_| Storage)?
            .fill(&mut *key)
            .map_err(|_| Storage)?;
        let cipher = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &*key).map_err(|_| Storage)?);
        Ok(Config {
            db: dir.join("pending.db"),
            endpoint: s.endpoint,
            token,
            tls: Arc::new(tls),
            capacity: s.capacity,
            cipher,
            _lock: lock,
        })
    }
    fn seal(&self, data: &[u8], aad: &str) -> Internal<Vec<u8>> {
        let n = nonce()?;
        let mut buf = data.to_vec();
        self.cipher
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(n),
                Aad::from(aad.as_bytes()),
                &mut buf,
            )
            .map_err(|_| "encrypt")?;
        buf.extend(n);
        Ok(buf)
    }
    fn unseal(&self, mut data: Vec<u8>, aad: &str) -> Internal<Vec<u8>> {
        if data.len() < 28 {
            return Err("truncated".into());
        }
        let n = data.split_off(data.len() - 12);
        Ok(self
            .cipher
            .open_in_place(
                Nonce::try_assume_unique_for_key(&n).map_err(|_| "nonce")?,
                Aad::from(aad.as_bytes()),
                &mut data,
            )
            .map_err(|_| "decrypt")?
            .to_vec())
    }
}

pub(super) struct Queue {
    db: Connection,
    pub cfg: Arc<Config>,
}
impl Queue {
    pub fn open(cfg: Arc<Config>) -> Internal<Self> {
        let db = Connection::open(&cfg.db)?;
        db.execute_batch("PRAGMA synchronous=FULL; PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS pending(id INTEGER PRIMARY KEY AUTOINCREMENT,bytes INTEGER,body BLOB);
            CREATE TABLE IF NOT EXISTS meta(id TEXT PRIMARY KEY,body BLOB);
            CREATE TABLE IF NOT EXISTS budget(id INTEGER PRIMARY KEY, used INTEGER);
            INSERT OR IGNORE INTO budget VALUES(1,0);
            CREATE TRIGGER IF NOT EXISTS inc AFTER INSERT ON pending BEGIN UPDATE budget SET used=used+new.bytes; END;
            CREATE TRIGGER IF NOT EXISTS dec AFTER DELETE ON pending BEGIN UPDATE budget SET used=used-old.bytes; END;")?;
        db.execute(
            "INSERT OR IGNORE INTO meta VALUES('key',?)",
            [cfg.seal(b"omni", "key")?],
        )?;
        let q = Self { db, cfg };
        if q.get("key")?.as_deref() != Some(b"omni") {
            return Err("profile mismatch".into());
        }
        Ok(q)
    }
    pub fn bytes(&self) -> Internal<u64> {
        Ok(self
            .db
            .query_row("SELECT used FROM budget", [], |r| r.get(0))?)
    }
    pub fn push(&mut self, p: &Packet) -> Result<()> {
        let n = p.pcm.len() as u64;
        if self.bytes().map_err(|_| CaptureError::Storage)? + n > self.cfg.capacity {
            return Err(CaptureError::Overflow);
        }
        // Keep the large PCM slice binary. Only serialize the descriptor.
        let mut data =
            serde_json::to_vec(&(&p.source, &p.id, p.wall_ms, p.elapsed_us, p.seq, p.start))
                .map_err(|_| CaptureError::Storage)?;
        data.push(0);
        data.extend_from_slice(&p.pcm);
        let body = self
            .cfg
            .seal(&data, "packet")
            .map_err(|_| CaptureError::Storage)?;
        self.db
            .execute(
                "INSERT INTO pending(bytes,body) VALUES(?,?)",
                params![n, body],
            )
            .map_err(|_| CaptureError::Storage)?;
        Ok(())
    }
    pub fn front(&self) -> Internal<Option<(i64, Packet)>> {
        let row = self
            .db
            .query_row("SELECT id,body FROM pending ORDER BY id LIMIT 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let Some((row, data)) = row else {
            return Ok(None);
        };
        let data = self.cfg.unseal(data, "packet")?;
        let split = data.iter().position(|v| *v == 0).ok_or("corrupt frame")?;
        let (source, id, wall_ms, elapsed_us, seq, start) = serde_json::from_slice(&data[..split])?;
        Ok(Some((
            row,
            Packet {
                source,
                id,
                wall_ms,
                elapsed_us,
                seq,
                start,
                pcm: data[split + 1..].to_vec(),
            },
        )))
    }
    pub fn remove(&self, row: i64) -> Internal<()> {
        self.db.execute("DELETE FROM pending WHERE id=?", [row])?;
        Ok(())
    }
    pub fn set(&self, id: &str, data: &[u8]) -> Internal<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO meta VALUES(?,?)",
            params![id, self.cfg.seal(data, id)?],
        )?;
        Ok(())
    }
    pub fn get(&self, id: &str) -> Internal<Option<Vec<u8>>> {
        self.db
            .query_row("SELECT body FROM meta WHERE id=?", [id], |r| r.get(0))
            .optional()?
            .map(|data| self.cfg.unseal(data, id))
            .transpose()
    }
}

#[test]
fn full_database_preserves_the_committed_packet_and_budget() {
    let dir = tempfile::tempdir().unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let cfg = Arc::new(
        Config::open(Settings {
            directory: dir.path().display().to_string(),
            endpoint: "wss://127.0.0.1:1/v1/upload".into(),
            token: "c".repeat(64),
            ca_pem: cert.cert.pem(),
            capacity: 1_000_000,
        })
        .unwrap(),
    );
    let mut q = Queue::open(cfg.clone()).unwrap();
    let mut packet = Packet {
        source: Source {
            device: "fixture".into(),
            rate: 24000,
            channels: 1,
            conversion: "none".into(),
        },
        id: "recording".into(),
        wall_ms: 0,
        elapsed_us: 0,
        seq: 0,
        start: 0,
        pcm: vec![5; 960],
    };
    q.push(&packet).unwrap();
    // Make SQLite reject page growth without filling the host filesystem.
    let pages: i64 =
        q.db.query_row("PRAGMA page_count", [], |r| r.get(0))
            .unwrap();
    q.db.execute_batch(&format!("PRAGMA max_page_count={pages}"))
        .unwrap();
    packet.seq = 1;
    packet.start = 480;
    packet.pcm = vec![6; 262144];
    assert!(matches!(q.push(&packet), Err(CaptureError::Storage)));
    drop(q);
    let mut q = Queue::open(cfg).unwrap();
    assert_eq!(q.bytes().unwrap(), 960);
    let (row, first) = q.front().unwrap().unwrap();
    assert_eq!((first.seq, first.pcm), (0, vec![5; 960]));
    q.remove(row).unwrap();
    assert!(q.front().unwrap().is_none());
    q.push(&packet).unwrap();
    assert_eq!(q.bytes().unwrap(), 262144);
}
