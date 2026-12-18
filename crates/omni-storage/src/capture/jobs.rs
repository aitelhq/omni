//! Durable range jobs. The authenticated session maps to exactly one device and library.
use super::{Result, Vault, fingerprint, random, write_secret};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use zeroize::Zeroizing;
pub mod dispatch;
pub mod integrations;
mod listening;
pub mod memory;
pub mod people;
mod retention;
pub mod search;
pub mod timeline;
pub mod vision;
pub use retention::{Impact, Retention};

const MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    Transcribe,
    Diarize,
    Checksum,
}

impl Operation {
    fn name(self) -> &'static str {
        match self {
            Self::Transcribe => "transcribe",
            Self::Diarize => "diarize",
            Self::Checksum => "checksum",
        }
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub library: String,
    pub recording: String,
    pub start: u64,
    pub end: u64,
    pub operation: Operation,
    pub model: String,
    pub config_digest: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Word {
    pub start: u64,
    pub end: u64,
    pub text: String,
}

/// Speaker slots have meaning only in the parent recording.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub start: u64,
    pub end: u64,
    pub speaker: u8,
}

fn valid_turns(j: &Job, turns: &[Turn]) -> bool {
    let mut ends = [j.start; 8];
    let mut previous = j.start;
    for turn in turns {
        if !(1..=8).contains(&turn.speaker)
            || turn.start < previous
            || turn.end <= turn.start
            || turn.end > j.end
        {
            return false;
        }
        let last = &mut ends[usize::from(turn.speaker - 1)];
        if turn.start < *last {
            return false;
        }
        *last = turn.end;
        previous = turn.start;
    }
    true
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Output {
    Transcript {
        text: String,
    },
    Timed {
        text: String,
        words: Vec<Word>,
        revision: u32,
    },
    Turns {
        turns: Vec<Turn>,
    },
    Speaker {
        label: String,
    },
    Checksum {
        sha256: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    pub library: String,
    pub recording: String,
    pub start: u64,
    pub end: u64,
    pub output: Output,
}

fn digest_ok(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn validate(j: &Job, r: &Submission) -> Result<()> {
    if r.library != j.library
        || r.recording != j.recording
        || r.start < j.start
        || r.end > j.end
        || r.start >= r.end
    {
        return Err("invalid source range".into());
    }
    match (&r.output, j.operation) {
        (Output::Transcript { text }, Operation::Transcribe) if !text.trim().is_empty() => Ok(()),
        (
            Output::Timed {
                text,
                words,
                revision,
            },
            Operation::Transcribe,
        ) if *revision > 0
            && r.start == j.start
            && r.end == j.end
            && (text.is_empty() || !text.trim().is_empty())
            && (!text.is_empty() || words.is_empty())
            && words.iter().all(|w| {
                w.start >= r.start && w.start < w.end && w.end <= r.end && !w.text.trim().is_empty()
            })
            && words.windows(2).all(|pair| pair[0].start <= pair[1].start) =>
        {
            Ok(())
        }
        (Output::Turns { turns }, Operation::Diarize)
            if r.start == j.start && r.end == j.end && valid_turns(j, turns) =>
        {
            Ok(())
        }
        (Output::Speaker { label }, Operation::Diarize)
            if !label.trim().is_empty() && label.len() <= 128 =>
        {
            Ok(())
        }
        (Output::Checksum { sha256 }, Operation::Checksum)
            if digest_ok(sha256) && r.start == j.start && r.end == j.end =>
        {
            Ok(())
        }
        _ => Err("invalid result type".into()),
    }
}

pub(super) fn require_audio(c: &Connection, stream: &str) -> Result<()> {
    c.query_row(
        "SELECT 1 FROM lifetimes WHERE stream=? AND audio_removed=0
        AND (audio_until IS NULL OR audio_until>unixepoch())",
        [stream],
        |_| Ok(()),
    )?;
    Ok(())
}

pub(super) fn source(c: &Connection, library: &str, recording: &str) -> Result<String> {
    Ok(c.query_row(
        "SELECT s.id FROM sessions s JOIN devices d ON s.device=d.id
        WHERE d.library=? AND s.recording=?",
        [library, recording],
        |r| r.get(0),
    )?)
}

fn metadata(c: &Connection, id: &str) -> Result<(Job, String)> {
    let (library,recording,start,end,op,model,config_digest,stream):(String,String,u64,u64,String,String,String,String)=
        c.query_row("SELECT d.library,s.recording,j.first_sample,j.end_sample,j.operation,j.model,j.config_digest,j.stream
        FROM jobs j JOIN sessions s ON j.stream=s.id JOIN devices d ON d.id=s.device WHERE j.id=?",[id],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?)))?;
    let operation = serde_json::from_value(serde_json::Value::String(op))?;
    Ok((
        Job {
            library,
            recording,
            start,
            end,
            operation,
            model,
            config_digest,
        },
        stream,
    ))
}

pub(super) fn format(c: &Connection, stream: &str) -> Result<omni_protocol::session::Offer> {
    let raw: String = c.query_row("SELECT format FROM sessions WHERE id=?", [stream], |r| {
        r.get(0)
    })?;
    Ok(serde_json::from_str(&raw)?)
}

// Ranges are half-open and measured in sample frames, across every channel.
// Only the requested bytes leave SQLite. Reject gaps rather than padding them.
fn read_range(c: &Connection, stream: &str, j: &Job) -> Result<Vec<u8>> {
    let stride = u64::from(format(c, stream)?.channels) * 2;
    let size = j
        .end
        .checked_sub(j.start)
        .and_then(|n| n.checked_mul(stride))
        .filter(|n| *n > 0 && *n <= MAX_BYTES)
        .ok_or("invalid job size")?;
    let mut data = Vec::with_capacity(size as usize);
    let mut stmt = c.prepare(
        "SELECT first_sample,end_sample,codec,pcm FROM chunks
        WHERE stream=?1 AND first_sample<?3 AND end_sample>?2 ORDER BY first_sample",
    )?;
    let mut rows = stmt.query(params![stream, j.start, j.end])?;
    while let Some(row) = rows.next()? {
        let first: u64 = row.get(0)?;
        let last: u64 = row.get(1)?;
        let decoded = super::archive::decode(row.get_ref(2)?.as_str()?, row.get(3)?)?;
        let a = ((first.max(j.start) - first) * stride) as usize;
        let b = ((last.min(j.end) - first) * stride) as usize;
        data.extend_from_slice(decoded.get(a..b).ok_or("corrupt range")?);
    }
    if data.len() != size as usize {
        return Err("audio range incomplete".into());
    }
    Ok(data)
}

fn operation_allowed(c: &Connection, stream: &str, op: Operation) -> Result<()> {
    require_audio(c, stream)?;
    if op != Operation::Checksum {
        c.query_row("SELECT 1 FROM lifetimes WHERE stream=? AND (text_until IS NULL OR text_until>unixepoch())",[stream],|_|Ok(()))?;
    }
    Ok(())
}

fn authorized(c: &Connection, id: &str, token: &str, allow_done: bool) -> Result<(Job, String)> {
    c.query_row(
        "SELECT 1 FROM jobs WHERE id=? AND lease_hash=? AND expires>unixepoch()
        AND (state='leased' OR (? AND state='done'))",
        params![id, fingerprint(token).0, allow_done],
        |_| Ok(()),
    )?;
    let (job, s) = metadata(c, id)?;
    operation_allowed(c, &s, job.operation)?;
    Ok((job, s))
}

impl Vault {
    pub fn enqueue(&mut self, j: &Job) -> Result<String> {
        if j.model.trim().is_empty() || j.model.len() > 128 || !digest_ok(&j.config_digest) {
            return Err("invalid model or config digest".into());
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stream = source(&tx, &j.library, &j.recording)?;
        operation_allowed(&tx, &stream, j.operation)?;
        read_range(&tx, &stream, j)?;
        let id = random()?;
        tx.execute(
            "INSERT INTO jobs(id,stream,first_sample,end_sample,operation,model,config_digest)
            VALUES(?,?,?,?,?,?,?) ON CONFLICT DO NOTHING",
            params![
                id.as_str(),
                stream,
                j.start,
                j.end,
                j.operation.name(),
                j.model,
                j.config_digest
            ],
        )?;
        let saved: String = tx.query_row(
            "SELECT id FROM jobs WHERE stream=? AND first_sample=? AND end_sample=?
            AND operation=? AND model=? AND config_digest=?",
            params![
                stream,
                j.start,
                j.end,
                j.operation.name(),
                j.model,
                j.config_digest
            ],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok(saved)
    }

    /// The local operator controls dispatch. Workers receive no pool credential.
    pub fn lease(
        &mut self,
        library: &str,
        operation: Operation,
        ttl: u32,
        out: &Path,
    ) -> Result<String> {
        Ok(self
            .lease_matching(library, Some(operation), None, ttl, out)?
            .0)
    }

    pub fn dispatch(
        &mut self,
        request: &dispatch::Request,
        ttl: u32,
        out: &Path,
    ) -> Result<dispatch::Selection> {
        let (_, selection) =
            self.lease_matching(&request.library, None, Some(request), ttl, out)?;
        selection.ok_or_else(|| "missing dispatch selection".into())
    }

    fn lease_matching(
        &mut self,
        library: &str,
        operation: Option<Operation>,
        request: Option<&dispatch::Request>,
        ttl: u32,
        out: &Path,
    ) -> Result<(String, Option<dispatch::Selection>)> {
        if !(1..=3600).contains(&ttl) {
            return Err("invalid lease duration".into());
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id: String = tx.query_row(
            "SELECT j.id FROM jobs j JOIN sessions s ON j.stream=s.id
            JOIN devices d ON d.id=s.device JOIN lifetimes l ON l.stream=s.id
            WHERE d.library=?1 AND (?2 IS NULL OR j.operation=?2) AND (?3 IS NULL OR j.id=?3) AND (j.state='queued' OR (j.state='leased' AND j.expires<=unixepoch()))
            AND l.audio_removed=0 AND (l.audio_until IS NULL OR l.audio_until>unixepoch())
            AND (j.operation='checksum' OR l.text_until IS NULL OR l.text_until>unixepoch())
            ORDER BY j.rowid LIMIT 1",
            params![library,operation.map(Operation::name),request.map(|r|r.job_id.as_str())],
            |r|r.get(0))
            .optional()?.ok_or("no eligible work")?;
        let (job, stream) = metadata(&tx, &id)?;
        let f = format(&tx, &stream)?;
        let selection = request.map(|r| r.select(&job, &f)).transpose()?;
        let token = random()?;
        let (expires, attempt): (i64, u64) = tx.query_row(
            "UPDATE jobs SET state='leased',lease_hash=?,expires=unixepoch()+?,attempts=attempts+1
            WHERE id=? RETURNING expires,attempts",
            params![fingerprint(&token).0, ttl, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut grant = serde_json::json!({"id":id,"job":job,
            "expires":expires,"attempt":attempt,"sample_rate_hz":f.sample_rate_hz,"channels":f.channels,"encoding":f.encoding});
        if let Some(selected) = &selection {
            grant["dispatch"] = serde_json::to_value(selected)?;
        }
        grant["token"] = token.as_str().into();
        let encoded = Zeroizing::new(serde_json::to_string(&grant)?);
        write_secret(out, &encoded)?;
        tx.commit()?;
        Ok((id, selection))
    }

    pub fn input(&mut self, id: &str, token: &str) -> Result<Vec<u8>> {
        let tx = self.0.transaction()?;
        let (j, s) = authorized(&tx, id, token, false)?;
        let bytes = read_range(&tx, &s, &j)?;
        tx.commit()?;
        Ok(bytes)
    }

    pub fn complete(&mut self, id: &str, token: &str, r: &Submission) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (job, _) = authorized(&tx, id, token, true)?;
        validate(&job, r)?;
        let content = serde_json::to_string(r)?;
        if content.len() > 65536 {
            return Err("oversize output".into());
        }
        let old: Option<String> = tx
            .query_row("SELECT content FROM artifacts WHERE id=?", [id], |row| {
                row.get(0)
            })
            .optional()?;
        if let Some(old) = old {
            if old != content {
                return Err("conflicting result".into());
            }
        } else {
            let class = if job.operation == Operation::Checksum {
                "audio"
            } else {
                "text"
            };
            tx.execute(
                "INSERT INTO artifacts(id,job,class,content) VALUES(?,?,?,?)",
                params![id, id, class, content],
            )?;
            if let Output::Transcript { text } | Output::Timed { text, .. } = &r.output {
                tx.execute("INSERT INTO result_index VALUES(?,?)", params![id, text])?;
            }
            tx.execute("UPDATE jobs SET state='done' WHERE id=?", [id])?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
