//! Read one consistent recording view without granting worker access to the vault.
use super::{Result, Submission, Vault, format, source};
use serde_json::{Value, json};

impl Vault {
    pub fn listening(&mut self, library: &str, recording: &str) -> Result<Value> {
        let tx = self.0.transaction()?;
        let stream = source(&tx, library, recording)?;
        let offer = format(&tx, &stream)?;
        let audio: bool = tx.query_row(
            "SELECT audio_removed=0 AND (audio_until IS NULL OR audio_until>unixepoch())
             FROM lifetimes WHERE stream=? AND (text_until IS NULL OR text_until>unixepoch())",
            [&stream],
            |r| r.get(0),
        )?;
        let mut committed: Vec<[u64; 2]> = Vec::new();
        if audio {
            let mut chunks = tx.prepare(
                "SELECT first_sample,end_sample FROM chunks WHERE stream=? ORDER BY first_sample",
            )?;
            for row in chunks.query_map([&stream], |r| Ok([r.get(0)?, r.get(1)?]))? {
                let [start, end] = row?;
                if let Some(last) = committed.last_mut().filter(|span| span[1] == start) {
                    last[1] = end;
                } else {
                    committed.push([start, end]);
                }
            }
        }
        let mut jobs = Vec::new();
        {
            // Enqueue order defines correction precedence even if completion is reversed.
            let mut stmt=tx.prepare(
                "SELECT j.id,j.operation,j.first_sample,j.end_sample,j.model,j.config_digest,
                        j.attempts,CASE WHEN j.state='leased' AND j.expires<=unixepoch()
                            THEN 'expired' ELSE j.state END,a.content
                 FROM jobs j LEFT JOIN artifacts a ON a.id=j.id AND a.job=j.id AND a.class='text'
                 WHERE j.stream=? AND j.operation IN ('transcribe','diarize') AND j.state!='cancelled'
                 ORDER BY j.rowid")?;
            let mut rows = stmt.query([&stream])?;
            while let Some(r) = rows.next()? {
                let result: Option<Submission> = r
                    .get::<_, Option<String>>(8)?
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()?;
                jobs.push(
                    json!({"id":r.get::<_,String>(0)?,"operation":r.get::<_,String>(1)?,
                    "start":r.get::<_,u64>(2)?,"end":r.get::<_,u64>(3)?,
                    "model":r.get::<_,String>(4)?,"config_digest":r.get::<_,String>(5)?,
                    "attempt":r.get::<_,u64>(6)?,"state":r.get::<_,String>(7)?,
                    "result":result}),
                );
            }
        }
        let names = super::people::review::names(&tx, library, &stream)?;
        tx.commit()?;
        Ok(
            json!({"schema":"listening.v1","library":library,"recording":recording,
            "sample_rate_hz":offer.sample_rate_hz,"channels":offer.channels,
            "voice_names":names,"audio_available":audio,"committed":committed,"jobs":jobs}),
        )
    }
}
