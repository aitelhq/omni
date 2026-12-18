//! Local extractive worker. Only exact passages may become supported claims.
use super::{Result, timeline::Reader};
use rusqlite::params;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

const MODEL: &str = "omni/extractive-frequency@1";

#[derive(Serialize, Debug, Clone)]
pub struct Citation {
    pub recording: String,
    pub job: String,
    pub start: u64,
    pub end: u64,
    pub text: String,
}
#[derive(Serialize, Debug)]
pub struct Summary {
    pub model: &'static str,
    pub claims: Vec<Citation>,
    pub uncertain: bool,
}

fn words(text: &str) -> HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 1)
        .map(str::to_lowercase)
        .collect()
}

fn summarize(passages: Vec<Citation>) -> Summary {
    let mut df = HashMap::new();
    let mut candidates = vec![];
    for p in passages {
        for sentence in p.text.split_inclusive(['.', '!', '?', '。', '\n']) {
            let text = sentence.trim();
            let terms = words(text);
            if terms.is_empty() || text.chars().count() > 512 {
                continue;
            }
            for w in &terms {
                *df.entry(w.clone()).or_insert(0usize) += 1
            }
            candidates.push((
                terms,
                Citation {
                    text: text.into(),
                    ..p.clone()
                },
            ))
        }
    }
    let mut seen = HashSet::new();
    candidates.sort_by_cached_key(|(terms, _)| {
        std::cmp::Reverse(terms.iter().map(|w| df[w]).sum::<usize>() * 100 / terms.len())
    });
    let mut claims: Vec<_> = candidates
        .into_iter()
        .filter(|(_, c)| seen.insert(c.text.to_lowercase()))
        .map(|(_, c)| c)
        .take(5)
        .collect();
    claims.sort_by_key(|c| c.start);
    Summary {
        model: MODEL,
        uncertain: claims.is_empty(),
        claims,
    }
}

impl Reader<'_> {
    pub(super) fn passages(&self, recording: Option<&str>) -> Result<Vec<Citation>> {
        let mut stmt=self.db.prepare("SELECT recording,id,first_sample,end_sample,json_extract(content,'$.output.text')
      FROM active_transcripts WHERE library=?1 AND (?2 IS NULL OR recording=?2) ORDER BY recording,first_sample,id")?;
        Ok(stmt
            .query_map(params![self.library, recording], |row| {
                Ok(Citation {
                    recording: row.get(0)?,
                    job: row.get(1)?,
                    start: row.get(2)?,
                    end: row.get(3)?,
                    text: row.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn summary(&self, id: &str) -> Result<Summary> {
        // Also check the source when no final spans have been published yet.
        self.db.query_row("SELECT 1 FROM sessions s JOIN devices d ON d.id=s.device JOIN lifetimes l ON s.id=l.stream
     WHERE d.library=? AND s.recording=? AND (l.text_until IS NULL OR l.text_until>unixepoch())",params![self.library,id],|_|Ok(()))?;
        let summary = summarize(self.passages(Some(id))?);
        self.db.execute("DELETE FROM summary_spans WHERE artifact IN (SELECT id FROM active_transcripts WHERE library=? AND recording=?)",params![self.library,id])?;
        let mut save=self.db.prepare("INSERT INTO summary_spans VALUES(?,?,?) ON CONFLICT(artifact) DO UPDATE SET excerpt=excerpt||char(10)||excluded.excerpt")?;
        for c in &summary.claims {
            save.execute(params![c.job, MODEL, c.text])?;
        }
        Ok(summary)
    }
}
