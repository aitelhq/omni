//! A single encrypted transaction covers audio, ranges, quota and replay state.
mod archive;
pub mod jobs;
#[cfg(feature = "postgres")]
pub mod managed;
pub mod recovery;
use omni_protocol::session::{Offer, Session};
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path};
use zeroize::Zeroizing;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn random() -> Result<Zeroizing<String>> {
    let mut secret = Zeroizing::new([0; 32]);
    SystemRandom::new()
        .fill(&mut *secret)
        .map_err(|_| "randomness unavailable")?;
    Ok(Zeroizing::new(hex::encode(*secret)))
}

fn write_secret(path: &Path, secret: &str) -> Result<()> {
    let mut options = fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(secret.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

pub fn new_key(path: &Path) -> Result<()> {
    write_secret(path, &random()?)
}

pub(crate) fn encrypted(db: &Path, key: &Path) -> Result<Connection> {
    let secret = Zeroizing::new(fs::read_to_string(key)?);
    let raw = secret.trim();
    if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid storage key".into());
    }
    let c = Connection::open(db)?;
    let pragma = Zeroizing::new(format!("PRAGMA key = \"x'{raw}'\";"));
    c.execute_batch(&pragma)
        .map_err(|_| "cannot set database key")?;
    let _: String = c.query_row("PRAGMA cipher_version", [], |r| r.get(0))?;
    c.execute_batch("PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY; PRAGMA synchronous=FULL; PRAGMA journal_mode=DELETE;")?;
    Ok(c)
}

#[derive(Clone)]
pub struct Grant([u8; 32]);
pub struct Vault(Connection);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub format: Offer,
    pub conversion: String,
    pub resume: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Ack {
    pub stream_id: String,
    pub highest: Option<u64>,
    pub contiguous: Option<u64>,
    pub missing: Vec<[u64; 2]>,
}

pub struct Upload {
    stream: String,
    session: Session,
    grant: Grant,
}

impl Upload {
    pub fn session(&self) -> &Session {
        &self.session
    }
}

fn fingerprint(token: &str) -> Grant {
    Grant(
        digest(&SHA256, token.as_bytes())
            .as_ref()
            .try_into()
            .unwrap(),
    )
}

fn owner(c: &Connection, g: &Grant) -> Result<String> {
    Ok(c.query_row(
        "SELECT id FROM devices WHERE digest=? AND revoked=0",
        [&g.0],
        |r| r.get(0),
    )?)
}

fn migrate(c: &Connection) -> Result<()> {
    let version: u32 = c.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version > 3 {
        return Err("unknown capture schema".into());
    }
    if version == 0 {
        c.execute_batch(include_str!("../migrations/capture.sql"))?;
    }
    if version < 2 {
        c.execute_batch(include_str!("../migrations/jobs.sql"))?;
    }
    if version < 3 {
        c.execute_batch(include_str!("../migrations/audio.sql"))?;
    }
    Ok(())
}

fn migrate_people(c: &Connection) -> Result<()> {
    c.execute_batch(include_str!("../migrations/people.sql"))?;
    if c.table_exists(None, "voice_names")? {
        // Import each earlier decision, including conflicts on replayed spans.
        c.execute_batch(
            "INSERT INTO voice_edits(stream,grant_id,first_sample,end_sample,decision,name,confirmed_at)
             SELECT j.stream,p.grant_id,p.first_sample,p.end_sample,n.decision,n.name,min(n.confirmed_at)
             FROM voice_names n JOIN voice_profiles p ON p.id=n.profile JOIN jobs j ON j.id=p.job
             GROUP BY j.stream,p.grant_id,p.first_sample,p.end_sample,n.decision,n.name;
             DROP VIEW IF EXISTS reviewable_voices;
             DROP TABLE voice_names;"
        )?;
    }
    Ok(())
}

impl Vault {
    pub fn open(path: &Path, key: &Path) -> Result<Self> {
        let mut c = encrypted(path, key)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        migrate(&tx)?;
        migrate_people(&tx)?;
        tx.execute_batch(include_str!("../migrations/timeline.sql"))?;
        tx.commit()?;
        Ok(Self(c))
    }

    pub fn pair(&mut self, device: &str, library: &str, quota: u64, out: &Path) -> Result<()> {
        if [device, library]
            .iter()
            .any(|x| x.trim().is_empty() || x.len() > 128)
        {
            return Err("invalid device or library".into());
        }
        let token = random()?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO devices(id,library,digest,quota) VALUES(?,?,?,?)",
            params![device, library, fingerprint(&token).0, quota],
        )?;
        write_secret(out, &token)?;
        tx.commit()?;
        Ok(())
    }

    pub fn revoke(&self, device: &str) -> Result<()> {
        if self
            .0
            .execute("UPDATE devices SET revoked=1 WHERE id=?", [device])?
            != 1
        {
            return Err("unknown device".into());
        }
        Ok(())
    }

    pub fn authorize(&self, token: &str) -> Result<Grant> {
        let grant = fingerprint(token);
        owner(&self.0, &grant)?;
        Ok(grant)
    }

    pub fn active(&self, grant: &Grant) -> bool {
        owner(&self.0, grant).is_ok()
    }

    pub fn start(&mut self, grant: Grant, h: Hello) -> Result<(Upload, Ack)> {
        if h.conversion.trim().is_empty() || h.conversion.len() > 128 {
            return Err("invalid conversion".into());
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let device = owner(&tx, &grant)?;
        let fmt = serde_json::to_string(&h.format)?;
        let (stream, recording) = if let Some(id) = h.resume {
            let rec:String=tx.query_row(
                "SELECT recording FROM sessions WHERE id=? AND device=? AND format=? AND conversion=?",
                params![id,device,fmt,h.conversion], |r|r.get(0))?;
            (id, rec)
        } else {
            let id = random()?.to_string();
            let rec = random()?.to_string();
            let created = tx.execute(
                "INSERT INTO sessions(id,recording,device,format,conversion)
                 SELECT ?,?,?,?,? WHERE (SELECT count(*) FROM sessions WHERE device=?)<4096",
                params![id, rec, device, fmt, h.conversion, device],
            )?;
            if created != 1 {
                return Err("stream limit".into());
            }
            (id, rec)
        };
        jobs::require_audio(&tx, &stream)?;
        let session = Session::negotiate(h.format, &recording, &stream)?;
        let ack = acknowledge(&tx, &stream)?;
        tx.commit()?;
        Ok((
            Upload {
                stream,
                session,
                grant,
            },
            ack,
        ))
    }

    pub fn commit(&mut self, u: &Upload, mut bytes: &[u8]) -> Result<Ack> {
        let frame = u.session.decode_replay(&mut bytes)?;
        if !bytes.is_empty() {
            return Err("trailing bytes".into());
        }
        let h = frame.header;
        let end = h.start_sample + h.sample_count;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let device = owner(&tx, &u.grant)?;
        jobs::require_audio(&tx, &u.stream)?;
        let next: u64 = tx.query_row(
            "SELECT next_seq FROM sessions WHERE id=? AND device=?",
            params![u.stream, device],
            |r| r.get(0),
        )?;
        if h.sequence >= next + 4096 || end > i64::MAX as u64 {
            return Err("outside replay window".into());
        }
        let previous = tx
            .query_row(
                "SELECT first_sample,end_sample,codec,pcm FROM chunks WHERE stream=? AND seq=?",
                params![u.stream, h.sequence],
                |r| {
                    Ok((
                        r.get::<_, u64>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Vec<u8>>(3)?,
                    ))
                },
            )
            .optional()?;
        let same = if let Some((first, last, codec, data)) = previous {
            Some(
                (first, last) == (h.start_sample, end)
                    && archive::decode(&codec, data)? == frame.pcm,
            )
        } else {
            None
        };
        match same {
            Some(false) => return Err("conflicting replay".into()),
            Some(true) => (),
            None => {
                let before:Option<(u64,u64)>=tx.query_row(
                    "SELECT seq,end_sample FROM chunks WHERE stream=? AND seq<? ORDER BY seq DESC LIMIT 1",
                    params![u.stream,h.sequence],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
                let after:Option<(u64,u64)>=tx.query_row(
                    "SELECT seq,first_sample FROM chunks WHERE stream=? AND seq>? ORDER BY seq LIMIT 1",
                    params![u.stream,h.sequence],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
                // Leave at least one sample per missing sequence. Contiguous
                // sequences must meet exactly, so no gap can be silently hidden.
                let (left_seq, left_end) = before.map_or((0, 0), |(seq, last)| (seq + 1, last));
                let left_gap = h.sequence - left_seq;
                if h.start_sample < left_end + left_gap
                    || (left_gap == 0 && h.start_sample != left_end)
                    || after.is_some_and(|(seq, first)| {
                        let gap = seq - h.sequence - 1;
                        first < end + gap || (gap == 0 && first != end)
                    })
                {
                    return Err("inconsistent sample ranges".into());
                }
                tx.execute(
                    "UPDATE devices SET used=used+? WHERE id=?",
                    params![h.payload_bytes, device],
                )?;
                tx.execute(
                    "INSERT INTO chunks(stream,seq,first_sample,end_sample,pcm,timing) VALUES(?,?,?,?,?,?)",
                    params![u.stream, h.sequence, h.start_sample, end, frame.pcm,h.timing.map(|t|serde_json::to_string(&t)).transpose()?],
                )?;
            }
        }
        let ack = acknowledge(&tx, &u.stream)?;
        tx.commit()?;
        Ok(ack)
    }
}

fn acknowledge(c: &Connection, stream: &str) -> Result<Ack> {
    let next: u64 = c.query_row("SELECT next_seq FROM sessions WHERE id=?", [stream], |r| {
        r.get(0)
    })?;
    let mut stmt = c.prepare("SELECT seq FROM chunks WHERE stream=? AND seq>=? ORDER BY seq")?;
    let mut cursor = next;
    let mut missing = vec![];
    for seq in stmt.query_map(params![stream, next], |r| r.get::<_, u64>(0))? {
        let seq = seq?;
        if seq > cursor {
            missing.push([cursor, seq]);
        }
        cursor = seq + 1;
    }
    let frontier = missing.first().map_or(cursor, |r| r[0]);
    if frontier != next {
        c.execute(
            "UPDATE sessions SET next_seq=? WHERE id=?",
            params![frontier, stream],
        )?;
    }
    Ok(Ack {
        stream_id: stream.to_owned(),
        highest: cursor.checked_sub(1),
        contiguous: frontier.checked_sub(1),
        missing,
    })
}

/// Hold an exclusive SQLite transaction while copying a rollback-journal DB.
/// Publish only a verified snapshot, never overwrite an existing destination.
pub fn snapshot(from: &Path, to: &Path, key: &Path, restore: bool) -> Result<()> {
    if !from.is_file() || from.metadata()?.len() == 0 {
        return Err("missing source vault".into());
    }
    let mut source = encrypted(from, key)?;
    let tx = source.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    tx.query_row("SELECT id FROM devices LIMIT 1", [], |_| Ok(()))
        .optional()?;
    let temp = tempfile::NamedTempFile::new_in(
        std::path::absolute(to)?.parent().ok_or("missing parent")?,
    )?;
    std::io::copy(&mut fs::File::open(from)?, &mut temp.as_file())?;
    tx.commit()?;
    {
        let target = encrypted(temp.path(), key)?;
        let check: String = target.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err("snapshot integrity failure".into());
        }
        if restore {
            migrate(&target)?;
            migrate_people(&target)?;
            target.execute_batch(include_str!("../migrations/timeline.sql"))?;
            target.execute("DELETE FROM readers", [])?;
            // An offline backup may predate a withdrawal. Require fresh opt-in.
            target.execute_batch(
                "INSERT INTO consent_events(id,library,participant,scope,decision,evidence)
                 SELECT lower(hex(randomblob(32))),library,participant,
                 'voice_profile_and_matching','restore_reset','restore' FROM voice_grants;
                 DELETE FROM voice_grants;",
            )?;
            target.execute_batch(
                "UPDATE devices SET revoked=1;
                UPDATE jobs SET lease_hash=NULL,expires=NULL,
                state=CASE WHEN state='leased' THEN 'queued' ELSE state END;",
            )?;
        }
    }
    temp.as_file().sync_all()?;
    temp.persist_noclobber(to)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn crash_before_commit() {
        // Run a separate process so Drop cannot roll the transaction back for us.
        if let Some(dir) = std::env::var_os("OMNI_TEST_CRASH_DIR") {
            let root = Path::new(&dir);
            let mut db = Vault::open(&root.join("live"), &root.join("key")).unwrap();
            let tx = db.0.transaction().unwrap();
            tx.execute_batch(
                "PRAGMA cache_size=1; UPDATE devices SET used=99;
                INSERT INTO chunks(stream,seq,first_sample,end_sample,pcm) VALUES('s',1,2,524290,zeroblob(1048576));",
            )
            .unwrap();
            std::process::exit(71);
        }
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("key");
        let live = dir.path().join("live");
        let copy = dir.path().join("copy");
        let restored = dir.path().join("restored");
        new_key(&key).unwrap();
        let mut v = Vault::open(&live, &key).unwrap();
        v.pair("device", "library", 1024, &dir.path().join("token"))
            .unwrap();
        v.0.execute_batch(
            "INSERT INTO sessions VALUES('s','r','device','{}','none',1);
            INSERT INTO chunks(stream,seq,first_sample,end_sample,pcm) VALUES('s',0,0,2,x'01020304');
            UPDATE devices SET used=4;",
        )
        .unwrap();
        drop(v);
        let code = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "capture::tests::crash_before_commit"])
            .env("OMNI_TEST_CRASH_DIR", dir.path())
            .status()
            .unwrap()
            .code();
        assert_eq!(code, Some(71));
        snapshot(&live, &copy, &key, false).unwrap();
        snapshot(&copy, &restored, &key, true).unwrap();
        let v = Vault::open(&restored, &key).unwrap();
        let row:(i64,i64,Vec<u8>,String)=v.0.query_row(
            "SELECT used,revoked,pcm,library FROM chunks JOIN sessions ON sessions.id=stream JOIN devices ON device=devices.id",
            [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
        assert_eq!(row, (4, 1, vec![1, 2, 3, 4], "library".to_owned()));
        assert_eq!(
            v.0.query_row("SELECT count(*) FROM chunks", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
}
