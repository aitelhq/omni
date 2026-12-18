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
        "SELECT p.job,p.speaker,p.first_sample,p.end_sample,n.name FROM eligible_profiles p
         JOIN voice_names n ON n.profile=p.id
         WHERE p.library=? AND p.stream=? ORDER BY p.first_sample,p.id",
    )?;
    Ok(q.query_map([library, stream], |r| {
        Ok(serde_json::json!({
            "job":r.get::<_,String>(0)?,"speaker":r.get::<_,u8>(1)?,"start":r.get::<_,u64>(2)?,
            "end":r.get::<_,u64>(3)?,"name":r.get::<_,String>(4)?
        }))
    })?
    .collect::<rusqlite::Result<_>>()?)
}

fn review(c: &Connection, library: &str) -> Result<Vec<ReviewGroup>> {
    let mut pending = BTreeMap::new();
    let mut confirmed = BTreeMap::new();
    let mut q = c.prepare(
        "SELECT id,recording,first_sample,end_sample,format,decision,name
         FROM reviewable_voices WHERE library=? AND model=? ORDER BY id",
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
                .entry(key)
                .or_insert(ReviewGroup {
                    name: Some(row.get(6)?),
                    clips: Vec::new(),
                })
                .clips
                .push(clip);
        } else {
            pending.insert(clip.id.clone(), clip);
        }
    }
    let ids: HashSet<_> = pending.keys().map(String::as_str).collect();
    let candidates = groups::review_candidates(c, library, &ids)?;
    let mut result = Vec::new();
    for candidate in candidates {
        let clips = candidate
            .profiles
            .iter()
            .map(|id| pending.remove(id).ok_or("missing review clip"))
            .collect::<std::result::Result<_, _>>()?;
        result.push(ReviewGroup { name: None, clips });
    }
    result.extend(confirmed.into_values());
    Ok(result)
}

impl Vault {
    pub fn review_voices(&mut self, library: &str) -> Result<Vec<ReviewGroup>> {
        let tx = self.0.transaction()?;
        let groups = review(&tx, library)?;
        tx.commit()?;
        Ok(groups)
    }

    pub fn confirm_voice(&mut self, library: &str, confirmation: Confirmation) -> Result<()> {
        let name = confirmation.name.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err("invalid name".into());
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Recompute the exact membership. A stale page cannot name a subset,
        // combine unrelated speakers, or replace another reviewer's decision.
        if !review(&tx, library)?
            .iter()
            .any(|g| g.name.is_none() && g.clips.iter().map(|c| &c.id).eq(&confirmation.profiles))
        {
            return Err("review changed".into());
        }
        let decision = random()?;
        for id in confirmation.profiles {
            if tx.execute(
                "INSERT INTO voice_names(profile,decision,name)
                 SELECT id,?1,?2 FROM reviewable_voices WHERE id=?3 AND library=?4 AND decision IS NULL",
                 params![decision.as_str(),name,id,library])?!=1 {
                return Err("clip expired".into());
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn review_audio(&mut self, library: &str, id: &str) -> Result<(u32, u16, Vec<u8>)> {
        let tx = self.0.transaction()?;
        let (job,start,end):(String,u64,u64)=tx.query_row(
            "SELECT job,first_sample,end_sample FROM reviewable_voices WHERE id=? AND library=? AND model=?",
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
