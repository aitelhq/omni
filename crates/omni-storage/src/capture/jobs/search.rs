//! Search only the active revision of a range. Text and timings stay in the vault.
use super::{Output, Result, Submission, Vault, Word, timeline::Reader};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    pub query: String,
    pub speaker: Option<String>,
    pub recording: Option<String>,
    pub start: Option<u64>,
    pub end: Option<u64>,
}
fn fold(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn spans(words: &[Word], text: &str, needle: &str, range: (u64, u64)) -> Vec<(u64, u64)> {
    let text = fold(text);
    let mut joined = String::new();
    let mut bounds = Vec::new();
    for w in words {
        joined.push_str(&fold(&w.text));
        bounds.resize(joined.len(), (w.start, w.end));
    }
    if text != joined || words.is_empty() {
        return vec![range];
    }
    joined
        .match_indices(needle)
        .map(|(i, _)| (bounds[i].0, bounds[i + needle.len() - 1].1))
        .collect()
}
impl Vault {
    pub fn rebuild_search(&mut self) -> Result<usize> {
        let tx = self.0.transaction()?;
        tx.execute("DELETE FROM result_index", [])?;
        let n=tx.execute("INSERT INTO result_index(artifact,payload) SELECT id,json_extract(content,'$.output.text') FROM active_transcripts",[])?;
        tx.commit()?;
        Ok(n)
    }
}
impl Reader<'_> {
    pub fn search(&self, q: &Search) -> Result<Vec<Value>> {
        let needle = fold(&q.query);
        let from = q.start.unwrap_or(0);
        let until = q.end.unwrap_or(i64::MAX as u64);
        if needle.is_empty() || q.query.len() > 512 || from >= until {
            return Err("invalid search".into());
        }
        let mut stmt=self.db.prepare("SELECT t.id,t.recording,t.content,i.payload,t.stream FROM active_transcripts t JOIN result_index i ON i.artifact=t.id
        WHERE t.library=?1 AND (?2 IS NULL OR t.recording=?2) AND t.end_sample>?3 AND t.first_sample<?4 ORDER BY t.recording,t.first_sample,t.id")?;
        let mut rows = stmt.query(params![self.library, q.recording, from, until])?;
        let mut names=self.db.prepare("SELECT DISTINCT name FROM attributed_voices WHERE library=? AND stream=? AND model=? AND decision IS NOT NULL AND first_sample<? AND end_sample>? ORDER BY name")?;
        let mut hits = vec![];
        while let Some(row) = rows.next()? {
            if !fold(row.get_ref(3)?.as_str()?).contains(&needle) {
                continue;
            }
            let result: Submission = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
            let (text, words) = match result.output {
                Output::Timed { text, words, .. } => (text, words),
                Output::Transcript { text } => (text, vec![]),
                _ => continue,
            };
            if !fold(&text).contains(&needle) {
                continue;
            }
            for (start, end) in spans(&words, &text, &needle, (result.start, result.end)) {
                if start >= until || end <= from {
                    continue;
                }
                let speakers = names
                    .query_map(
                        params![
                            self.library,
                            row.get_ref(4)?.as_str()?,
                            super::people::MODEL,
                            end,
                            start
                        ],
                        |r| r.get::<_, String>(0),
                    )?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                if q.speaker.as_ref().is_some_and(|s| {
                    !speakers
                        .iter()
                        .any(|name| name.to_lowercase() == s.to_lowercase())
                }) {
                    continue;
                }
                hits.push(json!({"job":row.get_ref(0)?.as_str()?,"recording":row.get_ref(1)?.as_str()?,"start":start,"end":end,"text":text,"speakers":speakers}));
                if hits.len() == 100 {
                    return Ok(hits);
                }
            }
        }
        Ok(hits)
    }
}
