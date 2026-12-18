//! Operator-only review. Never accept a client-supplied recording range for playback.
use super::{MODEL, Result, Vault, groups, random};
use crate::capture::jobs::{format, metadata, read_range};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Serialize)]
pub struct Clip {
    pub id: String,
    pub recording: String,
    pub start: u64,
    pub end: u64,
    pub rate: u32,
}

#[derive(Serialize)]
pub struct ReviewGroup {
    pub name: Option<String>,
    pub decision: Option<String>,
    pub needs_review: bool,
    pub clips: Vec<Clip>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Confirmation {
    pub profiles: Vec<String>,
    pub name: String,
}

pub(crate) fn names(c: &Connection, library: &str, stream: &str) -> Result<Vec<serde_json::Value>> {
    let mut q = c.prepare(
        "SELECT p.job,p.speaker,p.first_sample,p.end_sample,p.name FROM attributed_voices p
         WHERE p.library=? AND p.stream=? AND p.model=? AND decision IS NOT NULL ORDER BY p.first_sample,p.id",
    )?;
    Ok(q.query_map([library, stream, MODEL], |r| {
        Ok(serde_json::json!({
            "job":r.get::<_,String>(0)?,"speaker":r.get::<_,u8>(1)?,"start":r.get::<_,u64>(2)?,
            "end":r.get::<_,u64>(3)?,"name":r.get::<_,String>(4)?
        }))
    })?
    .collect::<rusqlite::Result<_>>()?)
}

fn review(c: &Connection, library: &str) -> Result<Vec<ReviewGroup>> {
    let mut result = Vec::new();
    let mut pending = BTreeMap::new();
    let mut confirmed = BTreeMap::new();
    let mut q = c.prepare(
        "SELECT id,recording,first_sample,end_sample,format,decision,name,needs_review
         FROM playable_voices WHERE library=? AND model=? ORDER BY id",
    )?;
    let mut rows = q.query(params![library, MODEL])?;
    while let Some(row) = rows.next()? {
        let offer: omni_protocol::session::Offer = serde_json::from_str(&row.get::<_, String>(4)?)?;
        let clip = Clip {
            id: row.get(0)?,
            recording: row.get(1)?,
            start: row.get(2)?,
            end: row.get(3)?,
            rate: offer.sample_rate_hz,
        };
        if let Some(key) = row.get::<_, Option<String>>(5)? {
            confirmed
                .entry(key.clone())
                .or_insert(ReviewGroup {
                    name: Some(row.get(6)?),
                    decision: Some(key),
                    needs_review: false,
                    clips: Vec::new(),
                })
                .clips
                .push(clip);
        } else if row.get::<_, bool>(7)? {
            result.push(ReviewGroup {
                name: None,
                decision: None,
                needs_review: true,
                clips: vec![clip],
            });
        } else {
            pending.insert(clip.id.clone(), clip);
        }
    }
    let ids: HashSet<_> = pending.keys().map(String::as_str).collect();
    let candidates = groups::review_candidates(c, library, &ids)?;
    for candidate in candidates {
        let clips = candidate
            .profiles
            .iter()
            .map(|id| pending.remove(id).ok_or("missing review clip"))
            .collect::<std::result::Result<_, _>>()?;
        result.push(ReviewGroup {
            name: None,
            clips,
            decision: None,
            needs_review: false,
        });
    }
    // Keep the last unmatched clip accessible after splitting an anonymous group.
    for clip in pending.into_values() {
        result.push(ReviewGroup {
            name: None,
            decision: None,
            needs_review: false,
            clips: vec![clip],
        });
    }
    result.extend(confirmed.into_values());
    Ok(result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub decision: Option<String>,
    pub profiles: Vec<String>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Correction {
    Merge {
        source: Selection,
        target: Selection,
    },
    Move {
        source: Selection,
        target: Selection,
        clip: String,
    },
    Split {
        source: Selection,
        clips: Vec<String>,
        name: String,
    },
}

impl Selection {
    fn resolve<'a>(&self, groups: &'a [ReviewGroup]) -> Result<&'a ReviewGroup> {
        groups
            .iter()
            .find(|g| {
                g.decision == self.decision && g.clips.iter().map(|c| &c.id).eq(&self.profiles)
            })
            .ok_or_else(|| "review changed".into())
    }
}

fn assign(
    tx: &Connection,
    library: &str,
    profiles: &[String],
    decision: &str,
    name: &str,
) -> Result<()> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err("invalid name".into());
    }
    for id in profiles {
        let (stream,grant,start,end):(String,String,u64,u64)=tx.query_row(
            "SELECT stream,grant_id,first_sample,end_sample FROM playable_voices WHERE library=? AND id=? AND model=?",
            params![library,id,MODEL],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        tx.execute("DELETE FROM voice_edits WHERE stream=? AND grant_id=? AND first_sample=? AND end_sample=?",
            params![stream,grant,start,end])?;
        tx.execute(
            "INSERT INTO voice_edits(stream,grant_id,first_sample,end_sample,decision,name)
                    VALUES(?,?,?,?,?,?)",
            params![stream, grant, start, end, decision, name],
        )?;
    }
    Ok(())
}

impl Vault {
    pub fn review_voices(&mut self, library: &str) -> Result<Vec<ReviewGroup>> {
        let tx = self.0.transaction()?;
        let groups = review(&tx, library)?;
        tx.commit()?;
        Ok(groups)
    }

    pub fn confirm_voice(&mut self, library: &str, confirmation: Confirmation) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let selection = Selection {
            profiles: confirmation.profiles,
            decision: None,
        };
        selection.resolve(&review(&tx, library)?)?;
        assign(
            &tx,
            library,
            &selection.profiles,
            &random()?,
            &confirmation.name,
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn correct_voice(&mut self, library: &str, edit: Correction) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let groups = review(&tx, library)?;
        let (source, selected, destination) = match &edit {
            Correction::Merge { source, target } => {
                (source, source.profiles.as_slice(), Some(target))
            }
            Correction::Move {
                source,
                target,
                clip,
            } => (source, std::slice::from_ref(clip), Some(target)),
            Correction::Split { source, clips, .. } => (source, clips.as_slice(), None),
        };
        source.resolve(&groups)?;
        let members: HashSet<_> = source.profiles.iter().collect();
        if selected.is_empty()
            || selected.iter().any(|id| !members.contains(id))
            || selected.iter().collect::<HashSet<_>>().len() != selected.len()
        {
            return Err("invalid clip selection".into());
        }
        if let Some(target) = destination {
            let group = target.resolve(&groups)?;
            let id = group
                .decision
                .as_deref()
                .ok_or("choose a confirmed destination")?;
            if source.decision.as_deref() == Some(id) {
                return Err("choose another group".into());
            }
            assign(
                &tx,
                library,
                selected,
                id,
                group.name.as_deref().ok_or("destination has no name")?,
            )?;
        } else if let Correction::Split { name, .. } = &edit {
            if selected.len() >= members.len() {
                return Err("select only part of this group".into());
            }
            assign(&tx, library, selected, &random()?, name)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn review_audio(&mut self, library: &str, id: &str) -> Result<(u32, u16, Vec<u8>)> {
        let tx = self.0.transaction()?;
        let (job,start,end):(String,u64,u64)=tx.query_row(
            "SELECT job,first_sample,end_sample FROM playable_voices WHERE id=? AND library=? AND model=?",
            params![id,library,MODEL],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        let (mut range, stream) = metadata(&tx, &job)?;
        if start < range.start || end > range.end || range.library != library {
            return Err("invalid review range".into());
        }
        range.start = start;
        range.end = end;
        let fmt = format(&tx, &stream)?;
        let pcm = read_range(&tx, &stream, &range)?;
        tx.commit()?;
        Ok((fmt.sample_rate_hz, fmt.channels, pcm))
    }
}
