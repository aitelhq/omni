//! Reader credentials and short-lived library sessions. Check in the same
//! transaction as the data read. Never accept a library supplied by a reader.
use super::{
    Job, Operation, Result, Vault, fingerprint, format, listening, random, read_range, source,
    write_secret,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Serialize, Deserialize)]
pub struct Cursor {
    pub created: i64,
    pub recording: String,
}

pub struct Reader<'a> {
    pub(super) db: &'a Connection,
    pub(super) library: String,
}

impl Vault {
    pub fn add_reader(&mut self, id: &str, library: &str, out: &Path) -> Result<()> {
        if [id, library]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 128)
        {
            return Err("invalid account".into());
        }
        let secret = random()?;
        let tx = self.0.transaction()?;
        tx.execute(
            "INSERT INTO readers VALUES(?,?,?)",
            params![id, library, fingerprint(&secret).0],
        )?;
        write_secret(out, &secret)?;
        tx.commit()?;
        Ok(())
    }
    pub fn remove_reader(&self, id: &str) -> Result<()> {
        if self.0.execute("DELETE FROM readers WHERE id=?", [id])? != 1 {
            return Err("unknown reader".into());
        }
        Ok(())
    }
    pub fn login(&mut self, id: &str, secret: &str) -> Result<String> {
        let token = random()?;
        let tx = self.0.transaction()?;
        tx.execute("DELETE FROM reader_sessions WHERE expires<=unixepoch()", [])?;
        if tx.execute("INSERT INTO reader_sessions SELECT ?,id,unixepoch()+900 FROM readers WHERE id=? AND digest=?",params![fingerprint(&token).0,id,fingerprint(secret).0])?!=1{return Err("denied".into())}
        tx.commit()?;
        Ok(token.to_string())
    }
    pub fn logout(&self, token: &str) -> Result<()> {
        self.0.execute(
            "DELETE FROM reader_sessions WHERE digest=?",
            [fingerprint(token).0],
        )?;
        Ok(())
    }
    pub fn with_reader<T>(
        &mut self,
        token: &str,
        f: impl FnOnce(&Reader<'_>) -> Result<T>,
    ) -> Result<T> {
        let tx = self.0.transaction()?;
        let library=tx.query_row("SELECT r.library FROM readers r JOIN reader_sessions s ON r.id=s.reader WHERE s.digest=? AND s.expires>unixepoch()",[fingerprint(token).0],|r|r.get(0))?;
        let data = f(&Reader { db: &tx, library })?;
        tx.commit()?;
        Ok(data)
    }
}
impl Reader<'_> {
    pub fn page(&self, after: Option<Cursor>, limit: usize) -> Result<Value> {
        if !(1..=100).contains(&limit) {
            return Err("invalid page size".into());
        }
        let cursor = after.unwrap_or(Cursor {
            created: -1,
            recording: String::new(),
        });
        let mut stmt=self.db.prepare("SELECT t.created,s.recording,l.audio_removed=0 AND (l.audio_until IS NULL OR l.audio_until>unixepoch()),
            (SELECT max(end_sample) FROM chunks WHERE stream=s.id)
            FROM timeline_dates t JOIN sessions s ON s.id=t.stream JOIN devices d ON s.device=d.id
            JOIN lifetimes l ON l.stream=s.id WHERE d.library=? AND (l.text_until IS NULL OR l.text_until>unixepoch())
            AND (t.created,s.recording)>(?,?) ORDER BY t.created,s.recording LIMIT ?")?;
        let mut rows = stmt.query(params![
            self.library,
            cursor.created,
            cursor.recording,
            limit + 1
        ])?;
        let mut items = Vec::new();
        let mut next = None;
        while let Some(row) = rows.next()? {
            if items.len() == limit {
                next = items.last().cloned();
                break;
            }
            let audio = row.get::<_, bool>(2)?;
            items.push(json!({"created":row.get::<_,i64>(0)?,"recording":row.get::<_,String>(1)?,"audio_available":audio,"end":row.get::<_,Option<u64>>(3)?.filter(|_|audio)}));
        }
        let next = next.map(serde_json::from_value::<Cursor>).transpose()?;
        Ok(json!({"items":items,"next":next}))
    }
    pub fn recording(&self, id: &str) -> Result<Value> {
        listening::snapshot(self.db, &self.library, id)
    }
    pub fn segment(&self, id: &str, job: &str) -> Result<Value> {
        self.recording(id)?["jobs"]
            .as_array_mut()
            .and_then(|jobs| jobs.iter_mut().find(|j| j["id"] == job))
            .map(Value::take)
            .ok_or_else(|| "missing segment".into())
    }
    pub fn audio(
        &self,
        id: &str,
        start: u64,
        end: u64,
        preview: bool,
    ) -> Result<(u32, u16, Vec<u8>)> {
        let stream = source(self.db, &self.library, id)?;
        self.db.query_row("SELECT 1 FROM lifetimes WHERE stream=? AND audio_removed=0 AND (audio_until IS NULL OR audio_until>unixepoch()) AND (text_until IS NULL OR text_until>unixepoch())",[&stream],|_|Ok(()))?;
        let fmt = format(self.db, &stream)?;
        if end.saturating_sub(start) > u64::from(fmt.sample_rate_hz) * if preview { 5 } else { 30 }
        {
            return Err("range too long".into());
        }
        let bytes = read_range(
            self.db,
            &stream,
            &Job {
                library: self.library.clone(),
                recording: id.into(),
                start,
                end,
                operation: Operation::Checksum,
                model: String::new(),
                config_digest: String::new(),
            },
        )?;
        Ok((fmt.sample_rate_hz, fmt.channels, bytes))
    }
}
