//! Expiration applies to the live vault. Offline backup lifetimes are separate.
use super::{Result, Vault, source};
use ring::digest::{SHA256, digest};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::Serialize;

#[derive(Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retention {
    pub audio_until: Option<i64>,
    pub text_until: Option<i64>,
    pub profile_until: Option<i64>,
}

#[derive(Serialize)]
pub struct Impact {
    pub recording: String,
    pub playback_available: bool,
    pub chunks: u64,
    pub images: u64,
    pub pcm_bytes: u64,
    pub active_jobs: u64,
    pub artifacts: u64,
    pub index_entries: u64,
    pub retention: Retention,
    pub voice_profiles: u64,
    pub voice_matches: u64,
    pub confirmation: String,
}

fn preview(c: &Connection, library: &str, recording: &str) -> Result<Impact> {
    let id = source(c, library, recording)?;
    let mut report = c.query_row(
        "SELECT
        audio_removed=0 AND (audio_until IS NULL OR audio_until>unixepoch()),
        (SELECT count(*) FROM chunks WHERE stream=?1),
        (SELECT coalesce(sum(coalesce(original_bytes,length(pcm))),0) FROM chunks WHERE stream=?1),
        (SELECT count(*) FROM jobs WHERE stream=?1 AND state IN ('queued','leased')),
        (SELECT count(*) FROM artifacts a JOIN jobs j ON a.job=j.id WHERE j.stream=?1) + (SELECT count(*) FROM summary_spans x JOIN jobs j ON j.id=x.artifact WHERE j.stream=?1) + (SELECT count(*) FROM image_text t JOIN visuals v ON v.id=t.image WHERE v.stream=?1),
        (SELECT count(*) FROM result_index i JOIN artifacts a ON i.artifact=a.id JOIN jobs j ON a.job=j.id WHERE j.stream=?1) + (SELECT count(*) FROM text_vectors v JOIN jobs j ON j.id=v.artifact WHERE j.stream=?1),
        audio_until,text_until,profile_until,
        (SELECT count(*) FROM voice_profiles p JOIN jobs j ON j.id=p.job WHERE j.stream=?1),
        (SELECT count(*) FROM voice_matches WHERE lhs IN (SELECT p.id FROM voice_profiles p JOIN jobs j ON j.id=p.job WHERE j.stream=?1)
            OR rhs IN (SELECT p.id FROM voice_profiles p JOIN jobs j ON j.id=p.job WHERE j.stream=?1))
        ,(SELECT count(*) FROM visuals WHERE stream=?1) FROM lifetimes WHERE stream=?1",
        [id],
        |r| {
        let chunks:u64=r.get(1)?;
        Ok(Impact{images:r.get(11)?,recording:recording.into(),playback_available:chunks>0 && r.get(0)?,chunks,
            pcm_bytes:r.get(2)?,active_jobs:r.get(3)?,artifacts:r.get(4)?,index_entries:r.get(5)?,
            retention:Retention{audio_until:r.get(6)?,text_until:r.get(7)?,profile_until:r.get(8)?},
            voice_profiles:r.get(9)?,voice_matches:r.get(10)?,confirmation:String::new()})
    })?;
    report.confirmation = hex::encode(digest(&SHA256, &serde_json::to_vec(&(library, &report))?));
    Ok(report)
}

fn remove_audio(c: &Connection, id: &str) -> Result<()> {
    c.execute("UPDATE devices SET used=used-(SELECT coalesce(sum(coalesce(original_bytes,length(pcm))),0) FROM chunks WHERE stream=?1)
        WHERE id=(SELECT device FROM sessions WHERE id=?1)",[id])?;
    c.execute("DELETE FROM chunks WHERE stream=?", [id])?;
    c.execute("UPDATE lifetimes SET audio_removed=1 WHERE stream=?", [id])?;
    Ok(())
}

fn purge(c: &Connection) -> Result<()> {
    let mut stmt = c.prepare(
        "SELECT stream FROM lifetimes WHERE audio_removed=0 AND audio_until<=unixepoch()",
    )?;
    let streams = stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    for id in streams {
        remove_audio(c, &id)?;
    }
    c.execute_batch(
        "UPDATE jobs SET state='cancelled',lease_hash=NULL,expires=NULL
         WHERE state IN ('queued','leased') AND EXISTS (
             SELECT 1 FROM lifetimes l WHERE l.stream=jobs.stream
             AND (l.audio_removed=1 OR (l.text_until<=unixepoch() AND jobs.operation!='checksum'))
         );
         DELETE FROM visuals WHERE id NOT IN (SELECT id FROM visible_images);
         DELETE FROM voice_edits WHERE stream IN (SELECT stream FROM lifetimes WHERE profile_until<=unixepoch());
         DELETE FROM voice_profiles WHERE id NOT IN (SELECT id FROM eligible_profiles);
         DELETE FROM artifacts WHERE EXISTS (
             SELECT 1 FROM jobs j JOIN lifetimes l ON l.stream=j.stream
             WHERE j.id=artifacts.job AND (
                 (artifacts.class='audio' AND l.audio_removed=1)
                 OR (artifacts.class='text' AND l.text_until<=unixepoch())
                 OR (artifacts.class='profile' AND l.profile_until<=unixepoch())
             )
         );",
    )?;
    Ok(())
}

impl Vault {
    pub fn preview(&mut self, library: &str, recording: &str) -> Result<Impact> {
        let tx = self.0.transaction()?;
        let report = preview(&tx, library, recording)?;
        tx.commit()?;
        Ok(report)
    }

    pub fn delete(&mut self, library: &str, recording: &str, confirmation: &str) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = source(&tx, library, recording)?;
        if preview(&tx, library, recording)?.confirmation != confirmation {
            return Err("preview changed or invalid confirmation".into());
        }
        tx.execute("INSERT INTO deletions VALUES(?,unixepoch())", [recording])?;
        tx.execute(
            "UPDATE jobs SET state='cancelled',lease_hash=NULL WHERE stream=?",
            [&id],
        )?;
        remove_audio(&tx, &id)?;
        tx.execute("DELETE FROM jobs WHERE stream=?", [&id])?;
        tx.execute("DELETE FROM sessions WHERE id=?", [&id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_retention(
        &mut self,
        library: &str,
        recording: &str,
        policy: Retention,
    ) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stream = source(&tx, library, recording)?;
        // Expired classes cannot be re-enabled by moving their deadline.
        tx.execute(
            "UPDATE lifetimes SET
            audio_until=CASE WHEN audio_until<=unixepoch() THEN audio_until ELSE coalesce(?,audio_until) END,
            text_until=CASE WHEN text_until<=unixepoch() THEN text_until ELSE coalesce(?,text_until) END,
            profile_until=CASE WHEN profile_until<=unixepoch() THEN profile_until ELSE coalesce(?,profile_until) END
            WHERE stream=?",
            params![
                policy.audio_until,
                policy.text_until,
                policy.profile_until,
                stream
            ],
        )?;
        purge(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub fn revoke_in_library(&self, library: &str, device: &str) -> Result<()> {
        if self.0.execute(
            "UPDATE devices SET revoked=1 WHERE library=? AND id=? AND revoked=0",
            [library, device],
        )? != 1
        {
            return Err("device unavailable".into());
        }
        Ok(())
    }
    pub fn privacy_inventory(&mut self, library: &str) -> Result<serde_json::Value> {
        let tx = self.0.transaction()?;
        let values = |sql: &str| -> Result<Vec<String>> {
            let mut stmt = tx.prepare(sql)?;
            Ok(stmt
                .query_map([library], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        };
        let devices = values("SELECT id FROM devices WHERE library=? AND revoked=0 ORDER BY id")?;
        let recordings = values(
            "SELECT recording FROM sessions s JOIN devices d ON s.device=d.id WHERE d.library=? ORDER BY recording",
        )?;
        let mut stmt = tx.prepare(
            "SELECT participant,id FROM voice_grants WHERE library=? ORDER BY participant",
        )?;
        let grants=stmt.query_map([library],|r|Ok(serde_json::json!({"participant":r.get::<_,String>(0)?,"id":r.get::<_,String>(1)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(serde_json::json!({"devices":devices,"recordings":recordings,"grants":grants}))
    }
    pub fn sweep(&mut self) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        purge(&tx)?;
        tx.commit()?;
        Ok(())
    }
}
