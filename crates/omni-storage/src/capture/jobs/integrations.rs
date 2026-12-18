//! Integration tokens are distinct from interactive, upload and worker credentials.
use super::{Result, Vault, fingerprint, random, timeline::Reader};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Search,
    Metadata,
    Source,
    Export,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Issue {
    pub library: String,
    pub scopes: Vec<Scope>,
    pub ttl: u32,
}

fn owner(db: &Connection, token: &str) -> Result<(String, String)> {
    Ok(db.query_row("SELECT r.id,r.library FROM readers r JOIN reader_sessions s ON s.reader=r.id WHERE s.digest=? AND s.expires>unixepoch()",[fingerprint(token).0],|r|Ok((r.get(0)?,r.get(1)?)))?)
}
fn audit(db: &Connection, id: &str, event: &str) -> Result<()> {
    db.execute(
        "INSERT INTO integration_audit(grant_id,event) VALUES(?,?)",
        [id, event],
    )?;
    Ok(())
}
impl Vault {
    pub fn issue_integration(&mut self, session: &str, req: Issue) -> Result<Value> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (reader, library) = owner(&tx, session)?;
        if req.library != library
            || req.scopes.is_empty()
            || req.scopes.len() > 4
            || !(1..=86400).contains(&req.ttl)
        {
            return Err("invalid scope or lifetime".into());
        }
        let id = random()?.to_string();
        let token = random()?;
        let expires: i64 = tx.query_row(
            "INSERT INTO integrations VALUES(?,?,?,?,unixepoch()+?) RETURNING expires",
            params![
                id,
                reader,
                fingerprint(&token).0,
                serde_json::to_string(&req.scopes)?,
                req.ttl
            ],
            |r| r.get(0),
        )?;
        audit(&tx, &id, "issued")?;
        tx.commit()?;
        Ok(
            json!({"id":id,"token":token.as_str(),"expires":expires,"library":library,"scopes":req.scopes}),
        )
    }
    pub fn revoke_integration(&mut self, session: &str, id: &str) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (reader, _) = owner(&tx, session)?;
        if tx.execute(
            "DELETE FROM integrations WHERE id=? AND reader=?",
            [id, &reader],
        )? != 1
        {
            return Err("unknown grant".into());
        }
        audit(&tx, id, "revoked")?;
        tx.commit()?;
        Ok(())
    }
    pub fn integration<T>(
        &mut self,
        token: &str,
        scope: Scope,
        work: impl FnOnce(&Reader<'_>) -> Result<T>,
    ) -> Result<T> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (id,library,scopes):(String,String,String)=tx.query_row("SELECT i.id,r.library,i.scopes FROM integrations i JOIN readers r ON r.id=i.reader WHERE i.digest=? AND i.expires>unixepoch()",[fingerprint(token).0],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        if !serde_json::from_str::<Vec<Scope>>(&scopes)?.contains(&scope) {
            audit(&tx, &id, "denied")?;
            tx.commit()?;
            return Err("denied".into());
        }
        let data = work(&Reader { db: &tx, library });
        let event = serde_json::to_value(scope)?;
        audit(
            &tx,
            &id,
            if data.is_ok() {
                event.as_str().ok_or("invalid scope")?
            } else {
                "denied"
            },
        )?;
        tx.commit()?;
        data
    }
}

impl Reader<'_> {
    pub fn active_source(&self, recording: &str, job: &str) -> Result<Value> {
        Ok(self.db.query_row("SELECT first_sample,end_sample,json_extract(content,'$.output.text') FROM active_transcripts WHERE library=? AND recording=? AND id=?",params![self.library,recording,job],|r|Ok(json!({"recording":recording,"job":job,"start":r.get::<_,u64>(0)?,"end":r.get::<_,u64>(1)?,"text":r.get::<_,String>(2)?})))?)
    }
}
