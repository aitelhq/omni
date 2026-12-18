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

const E5: &str = "multilingual-e5-small@761b726dd34fb83930e26aab4e9ac3899aa1fa78/int8-mean512-v1";

#[derive(Serialize)]
pub struct Hit {
    pub source: Citation,
    pub score: f32,
    pub model: &'static str,
}

fn valid(v: &[f32]) -> bool {
    v.len() == 384 && (v.iter().map(|x| x * x).sum::<f32>() - 1.).abs() < 0.001
}
impl super::Vault {
    pub fn retrieve(
        &mut self,
        token: &str,
        query: &str,
        encode: impl FnOnce(Vec<String>) -> Result<Vec<Vec<f32>>>,
    ) -> Result<Vec<Hit>> {
        if query.trim().is_empty() || query.len() > 1024 {
            return Err("invalid query".into());
        }
        let missing=self.with_reader(token,|r|{
    let mut stmt=r.db.prepare("SELECT t.id,json_extract(t.content,'$.output.text') FROM active_transcripts t
        LEFT JOIN text_vectors v ON v.artifact=t.id AND v.model=? WHERE t.library=? AND v.artifact IS NULL ORDER BY t.id LIMIT 256")?;
    Ok(stmt.query_map(params![E5,r.library],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
 })?;
        let texts = std::iter::once(query.to_string())
            .chain(missing.iter().map(|(_, text)| text.clone()))
            .collect();
        // Run inference without a vault lock. Revocation and replacement may win.
        let vectors = encode(texts)?;
        if vectors.len() != missing.len() + 1 || !vectors.iter().all(|v| valid(v)) {
            return Err("invalid vectors".into());
        }
        self.with_reader(token,|r|{
    let mut save=r.db.prepare("INSERT OR REPLACE INTO text_vectors SELECT id,?,? FROM active_transcripts WHERE library=? AND id=?")?;
    for ((id,_),vector) in missing.iter().zip(&vectors[1..]){
       let bytes:Vec<_>=vector.iter().flat_map(|v|v.to_le_bytes()).collect();
       save.execute(params![E5,bytes,r.library,id])?;
    }
    let mut read=r.db.prepare("SELECT t.recording,t.id,t.first_sample,t.end_sample,json_extract(t.content,'$.output.text'),v.vector FROM active_transcripts t
       JOIN text_vectors v ON v.artifact=t.id WHERE t.library=? AND v.model=? ORDER BY t.id")?;
    let mut rows=read.query(params![r.library,E5])?;
    let mut hits=vec![];
    while let Some(row)=rows.next()?{
       let bytes=row.get_ref(5)?.as_blob()?;
       let score=bytes.as_chunks::<4>().0.iter().zip(&vectors[0]).map(|(x,y)|f32::from_le_bytes(*x)*y).sum();
       hits.push(Hit{source:Citation{recording:row.get(0)?,job:row.get(1)?,start:row.get(2)?,end:row.get(3)?,text:row.get(4)?},score,model:E5});
    }
    hits.sort_by(|a,b|b.score.total_cmp(&a.score));
    hits.truncate(10);
    Ok(hits)
 })
    }
}

#[derive(Serialize)]
pub struct Answer {
    pub excerpts: Vec<Citation>,
    pub abstained: bool,
    pub compare_sources: bool,
}
/// Extractive answers only. A nearest neighbour exists even for an unrelated query.
pub fn answer(query: &str, hits: Vec<Hit>) -> Answer {
    let mut terms = words(query);
    terms.retain(|t| {
        !matches!(
            t.as_str(),
            "what"
                | "where"
                | "when"
                | "why"
                | "the"
                | "is"
                | "are"
                | "does"
                | "was"
                | "did"
                | "do"
                | "and"
                | "to"
                | "at"
                | "of"
                | "for"
                | "on"
                | "in"
                | "how"
                | "my"
                | "it"
                | "who"
                | "언제"
                | "어디"
                | "무엇"
                | "알려줘"
                | "언제인가요"
                | "어디인가요"
                | "오늘"
                | "내일"
        )
    });
    let mut seen = HashSet::new();
    let mut excerpts = vec![];
    for hit in hits {
        if terms.is_empty() || hit.score < 0.78 {
            continue;
        }
        for sentence in hit.source.text.split_inclusive(['.', '!', '?', '。', '\n']) {
            let text = sentence.trim();
            let tokens = words(text);
            if text.ends_with('?')
                || tokens.len() <= terms.len()
                || !terms.iter().all(|t| {
                    tokens.iter().any(|w| {
                        w == t
                            || (t.chars().any(|c| ('가'..='힣').contains(&c))
                                && (w.starts_with(t) || t.starts_with(w)))
                    })
                })
                || !seen.insert(text.to_lowercase())
            {
                continue;
            }
            excerpts.push(Citation {
                text: text.to_owned(),
                ..hit.source.clone()
            });
            if excerpts.len() == 5 {
                break;
            }
        }
        if excerpts.len() == 5 {
            break;
        }
    }
    Answer {
        abstained: excerpts.is_empty(),
        compare_sources: excerpts.len() > 1,
        excerpts,
    }
}

#[test]
fn show_conflicting_sources_and_decline_unsupported_answers() {
    let hit = |text: &str| Hit {
        model: E5,
        score: 0.96,
        source: Citation {
            recording: "r".into(),
            job: "j".into(),
            start: 1,
            end: 2,
            text: text.into(),
        },
    };
    let a = answer(
        "When is the meeting?",
        vec![hit("Meeting on Tuesday."), hit("Meeting on Wednesday.")],
    );
    assert!(a.compare_sources && a.excerpts.len() == 2);
    assert!(answer("What is the weather?", vec![hit("Meeting on Tuesday.")]).abstained);
    assert!(
        answer("회의 언제", vec![hit("회의는 금요일입니다.")])
            .excerpts
            .len()
            == 1
    );
    assert!(answer("meeting", vec![]).abstained);
}
