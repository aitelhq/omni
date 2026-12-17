//! Library-scoped SQLite metadata. Source ranges use an exclusive end.
#![forbid(unsafe_code)]
pub mod capture;
pub mod spool;
use rusqlite::{Connection, Result, TransactionBehavior, params};
use std::path::Path;

const MIGRATIONS: &[&str] = &[include_str!("../migrations/001.sql")];

pub struct Store(Connection);

#[derive(Debug, PartialEq, Eq)]
pub struct SampleRange {
    pub sequence: u64,
    pub start: u64,
    pub end: u64,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let mut db = Connection::open(path)?;
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: usize = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let pending = MIGRATIONS.get(version..).ok_or_else(|| {
            rusqlite::Error::InvalidParameterName(format!("unsupported schema version {version}"))
        })?;
        if !pending.is_empty() {
            for migration in pending {
                tx.execute_batch(migration)?;
            }
            tx.pragma_update(None, "user_version", MIGRATIONS.len())?;
        }
        tx.commit()?;
        Ok(Self(db))
    }

    pub fn add_library(&self, library: &str) -> Result<()> {
        self.0
            .execute("INSERT INTO libraries(id) VALUES (?)", [library])?;
        Ok(())
    }

    pub fn add_recording(&self, library: &str, recording: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO recordings(library_id,id) VALUES (?,?)",
            [library, recording],
        )?;
        Ok(())
    }

    pub fn add_stream(
        &self,
        library: &str,
        recording: &str,
        stream: &str,
        rate: u32,
        channels: u16,
    ) -> Result<()> {
        self.0.execute(
            "INSERT INTO streams(library_id,recording_id,id,rate_hz,channels) VALUES (?,?,?,?,?)",
            params![library, recording, stream, rate, channels],
        )?;
        Ok(())
    }

    pub fn append(&self, library: &str, stream: &str, range: &SampleRange) -> Result<()> {
        self.0.execute("INSERT INTO sample_ranges(library_id,stream_id,sequence,start_sample,end_sample) VALUES (?,?,?,?,?)",
                       params![library,stream,range.sequence,range.start,range.end])?;
        Ok(())
    }

    pub fn ranges(&self, library: &str, stream: &str) -> Result<Vec<SampleRange>> {
        let mut query = self.0.prepare("SELECT sequence,start_sample,end_sample FROM sample_ranges WHERE library_id=? AND stream_id=? ORDER BY sequence")?;
        query
            .query_map([library, stream], |r| {
                Ok(SampleRange {
                    sequence: r.get(0)?,
                    start: r.get(1)?,
                    end: r.get(2)?,
                })
            })?
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persists_scoped_ranges_and_rejects_conflicts() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let db = Store::open(&path)?;
        db.add_library("a")?;
        db.add_library("b")?;
        db.add_recording("a", "rec")?;
        assert!(db.add_stream("b", "rec", "s", 48000, 1).is_err());
        db.add_stream("a", "rec", "s", 48000, 1)?;
        let range = SampleRange {
            sequence: 12,
            start: 57600,
            end: 62400,
        };
        db.append("a", "s", &range)?;
        assert!(db.append("b", "s", &range).is_err());
        assert!(db.append("a", "s", &range).is_err());
        assert!(
            db.append(
                "a",
                "s",
                &SampleRange {
                    sequence: 13,
                    start: 20,
                    end: 20
                }
            )
            .is_err()
        );
        drop(db);
        let reopened = Store::open(path)?;
        assert!(reopened.ranges("b", "s")?.is_empty());
        assert_eq!(reopened.ranges("a", "s")?, [range]);
        Ok(())
    }

    #[test]
    fn refuses_newer_database() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        Connection::open(&path)?.pragma_update(None, "user_version", 99)?;
        assert!(Store::open(path).is_err());
        Ok(())
    }
}
