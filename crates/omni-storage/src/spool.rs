//! One encrypted offline queue per stream. Never silently overwrite unacknowledged data.
use crate::capture::{Ack, Result, encrypted};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::Path;

pub struct Spool {
    db: Connection,
    stream: String,
    limit: u64,
}

impl Spool {
    pub fn open(path: &Path, key: &Path, stream: &str, limit: u64) -> Result<Self> {
        let db = encrypted(path, key)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS binding(id INTEGER PRIMARY KEY CHECK(id=1),stream TEXT NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS pending(seq INTEGER PRIMARY KEY,wire BLOB NOT NULL) STRICT;")?;
        db.execute("INSERT OR IGNORE INTO binding VALUES(1,?)", [stream])?;
        let saved: String = db.query_row("SELECT stream FROM binding", [], |r| r.get(0))?;
        if saved != stream {
            return Err("spool belongs to another stream".into());
        }
        Ok(Self {
            db,
            limit,
            stream: stream.to_owned(),
        })
    }

    /// Queue a complete length-prefixed frame. On overflow the caller must
    /// pause capture and show the gap rather than synthesizing audio.
    pub fn push(&mut self, seq: u64, wire: &[u8]) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (bytes, count): (u64, u64) = tx.query_row(
            "SELECT coalesce(sum(length(wire)),0),count(*) FROM pending",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if wire.is_empty() || bytes + wire.len() as u64 > self.limit || count >= 4096 {
            return Err("capture buffer full or empty input".into());
        }
        tx.execute("INSERT INTO pending VALUES(?,?)", params![seq, wire])?;
        tx.commit()?;
        Ok(())
    }

    /// Return the earliest gap first. A requested sequence absent locally
    /// is reported explicitly so the UI can mark an unrecoverable gap.
    pub fn replay(&mut self, ack: &Ack) -> Result<Option<(u64, Vec<u8>)>> {
        if ack.stream_id != self.stream {
            return Err("acknowledgement belongs to another stream".into());
        }
        if let Some(seq) = ack.contiguous {
            self.db.execute("DELETE FROM pending WHERE seq<=?", [seq])?;
        }
        if let Some([first, _]) = ack.missing.first() {
            let frame = self
                .db
                .query_row("SELECT wire FROM pending WHERE seq=?", [first], |r| {
                    r.get::<_, Vec<u8>>(0)
                })
                .optional()?
                .ok_or("missing audio unavailable locally")?;
            return Ok(Some((*first, frame)));
        }
        let next = ack.highest.map_or(0, |n| n.saturating_add(1));
        Ok(self
            .db
            .query_row(
                "SELECT seq,wire FROM pending WHERE seq>=? ORDER BY seq LIMIT 1",
                [next],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
}
