//! Local operator policy. Worker input and result APIs never issue consent.
use super::{Output, Result, Submission, Turn, Vault, random, require_audio};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    VoiceProfileAndMatching,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Decline,
    Withdraw,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Consent {
    pub library: String,
    pub participant: String,
    pub scope: Scope,
    pub decision: Decision,
    pub evidence: String,
    /// Allow must acknowledge the latest decision, including a withdrawal.
    pub previous: Option<String>,
}

fn latest(c: &Connection, library: &str, participant: &str) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT id FROM consent_events WHERE library=? AND participant=? ORDER BY rowid DESC LIMIT 1",
        [library, participant], |r| r.get(0),
    ).optional()?)
}

impl Vault {
    pub fn record_consent(&mut self, event: &Consent) -> Result<String> {
        let Consent {
            library,
            participant,
            scope,
            decision,
            evidence,
            previous,
        } = event;
        for value in [library, participant, evidence] {
            if value.trim().is_empty()
                || value.trim() != value
                || value.len() > 128
                || value.contains(char::is_control)
            {
                return Err("invalid consent reference".into());
            }
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if *decision == Decision::Withdraw
            && previous.is_some()
            && &latest(&tx, library, participant)? != previous
        {
            return Err("stale withdrawal".into());
        }
        if *decision == Decision::Allow {
            tx.query_row("SELECT 1 FROM devices WHERE library=?", [library], |_| {
                Ok(())
            })?;
            if &latest(&tx, library, participant)? != previous {
                return Err("stale consent decision".into());
            }
            if tx
                .query_row(
                    "SELECT 1 FROM voice_grants WHERE library=? AND participant=?",
                    [library, participant],
                    |_| Ok(()),
                )
                .optional()?
                .is_some()
            {
                return Err("already opted in".into());
            }
        }
        let id = random()?.to_string();
        let decision_name = serde_json::to_value(decision)?;
        let scope_name = serde_json::to_value(scope)?;
        tx.execute("INSERT INTO consent_events(id,library,participant,scope,decision,evidence) VALUES(?,?,?,?,?,?)",
            params![id,library,participant,scope_name.as_str(),decision_name.as_str(),evidence])?;
        if *decision == Decision::Allow {
            tx.execute(
                "INSERT INTO voice_grants VALUES(?,?,?)",
                params![id, library, participant],
            )?;
        } else {
            // Cascades include pending work and both sides of each match.
            tx.execute(
                "DELETE FROM voice_grants WHERE library=? AND participant=?",
                [library, participant],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn consent_status(&self, library: &str, participant: &str) -> Result<serde_json::Value> {
        Ok(self
            .0
            .query_row(
                "SELECT e.id,e.scope,e.decision,e.evidence,e.recorded_at,g.id IS NOT NULL
             FROM consent_events e LEFT JOIN voice_grants g ON g.id=e.id
             WHERE e.library=? AND e.participant=? ORDER BY e.rowid DESC LIMIT 1",
                [library, participant],
                |r| {
                    Ok(serde_json::json!({
                        "id":r.get::<_,String>(0)?, "scope":r.get::<_,String>(1)?,
                        "decision":r.get::<_,String>(2)?, "evidence":r.get::<_,String>(3)?,
                        "recorded_at":r.get::<_,i64>(4)?, "allowed":r.get::<_,bool>(5)?
                    }))
                },
            )
            .optional()?
            .unwrap_or_else(|| serde_json::json!({"decision":"unknown","allowed":false})))
    }

    #[cfg(test)]
    pub(super) fn begin_profile(
        &mut self,
        library: &str,
        participant: &str,
        grant: &str,
        job: &str,
        turn: &Turn,
        model: &str,
    ) -> Result<String> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        authorize(&tx, library, participant, grant, job, turn)?;
        let id = reserve(&tx, grant, job, turn, model)?;
        tx.commit()?;
        Ok(id)
    }

    pub fn begin_match(&self, library: &str, left: &str, right: &str) -> Result<String> {
        let id = random()?.to_string();
        if self.0.execute("INSERT INTO voice_matches(id,lhs,rhs)
            SELECT ?1,a.id,b.id FROM eligible_profiles a JOIN eligible_profiles b
            ON a.library=b.library AND a.model=b.model AND length(a.embedding)=length(b.embedding) AND a.stream!=b.stream
            WHERE a.library=?2 AND a.id=?3 AND b.id=?4 AND a.embedding IS NOT NULL AND b.embedding IS NOT NULL",
            params![id,library,left,right])?!=1 {
            return Err("ineligible voice comparison".into());
        }
        Ok(id)
    }

    /// Matchers must stop when this check fails, including between batches.
    pub fn match_active(&self, id: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM voice_matches m JOIN eligible_profiles a ON a.id=m.lhs
             JOIN eligible_profiles b ON b.id=m.rhs WHERE m.id=? AND m.score IS NULL)",
            [id],
            |r| r.get(0),
        )?)
    }

    pub fn finish_match(&self, id: &str, score: f64) -> Result<()> {
        if !score.is_finite()
            || self.0.execute(
                "UPDATE voice_matches SET score=? WHERE id=? AND score IS NULL
             AND EXISTS(SELECT 1 FROM eligible_profiles WHERE id=voice_matches.lhs)
             AND EXISTS(SELECT 1 FROM eligible_profiles WHERE id=voice_matches.rhs)",
                params![score, id],
            )? != 1
        {
            return Err("ineligible match result".into());
        }
        Ok(())
    }
}

fn authorize(
    tx: &Connection,
    library: &str,
    participant: &str,
    grant: &str,
    job: &str,
    turn: &Turn,
) -> Result<String> {
    let (stream, content): (String, String) = tx.query_row(
        "SELECT j.stream,a.content FROM jobs j JOIN sessions s ON s.id=j.stream
             JOIN devices d ON d.id=s.device JOIN lifetimes l ON l.stream=s.id
             JOIN artifacts a ON a.id=j.id AND a.job=j.id AND a.class='text'
             JOIN voice_grants g ON g.library=d.library
             WHERE g.id=? AND g.library=? AND g.participant=? AND j.id=?
             AND j.operation='diarize' AND j.state='done'
             AND (l.text_until IS NULL OR l.text_until>unixepoch())
             AND (l.profile_until IS NULL OR l.profile_until>unixepoch())",
        params![grant, library, participant, job],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    require_audio(tx, &stream)?;
    let Output::Turns { turns } = serde_json::from_str::<Submission>(&content)?.output else {
        return Err("missing speaker turns".into());
    };
    let mut overlaps = turns
        .iter()
        .filter(|t| t.start < turn.end && turn.start < t.end);
    if turn.start >= turn.end
        || !overlaps.next().is_some_and(|t| {
            t.speaker == turn.speaker && t.start <= turn.start && t.end >= turn.end
        })
        || overlaps.next().is_some()
    {
        return Err("ambiguous voice source".into());
    }

    Ok(stream)
}

fn reserve(tx: &Connection, grant: &str, job: &str, turn: &Turn, model: &str) -> Result<String> {
    let id = random()?.to_string();
    tx.execute(
        "INSERT INTO voice_profiles(id,grant_id,job,speaker,first_sample,end_sample,model)
         VALUES(?,?,?,?,?,?,?)",
        params![id, grant, job, turn.speaker, turn.start, turn.end, model],
    )?;
    Ok(id)
}

mod embeddings;
mod groups;
pub mod review;
pub use embeddings::{DIMENSIONS, EmbeddingReceipt, EmbeddingRequest, MODEL};
pub use groups::{Suggestion, VoiceGroups};
pub(super) fn finish_profile(c: &Connection, id: &str, embedding: &[u8]) -> Result<()> {
    if embedding.is_empty()
        || embedding.len() > 65536
        || c.execute(
            "UPDATE voice_profiles SET embedding=? WHERE id=? AND embedding IS NULL
             AND id IN (SELECT id FROM eligible_profiles WHERE id=?2)",
            params![embedding, id],
        )? != 1
    {
        return Err("ineligible profile result".into());
    }
    Ok(())
}
