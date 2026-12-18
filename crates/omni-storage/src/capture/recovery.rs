//! A separate encrypted policy export can be newer than the media backup.
//! Nothing in the staging directory is served before replay and verification.
use super::{Result, Vault, encrypted, jobs::Retention, snapshot};
use rusqlite::{Connection, OptionalExtension, params};
use std::{fs, path::Path};

fn identity(db: &Connection) -> Result<(String, i64)> {
    Ok(db.query_row(
        "SELECT origin,revision FROM recovery_identity WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

impl Vault {
    pub fn recovery_policy(&mut self, out: &Path, key: &Path) -> Result<()> {
        let tx = self.0.transaction()?;
        let temp = tempfile::NamedTempFile::new_in(
            std::path::absolute(out)?.parent().ok_or("missing parent")?,
        )?;
        {
            let mut db = encrypted(temp.path(), key)?;
            let policy = db.transaction()?;
            policy.execute_batch("CREATE TABLE recovery_identity(singleton INTEGER PRIMARY KEY,origin TEXT,revision INTEGER);
      CREATE TABLE removals(recording TEXT PRIMARY KEY,deleted_at INTEGER);
      CREATE TABLE deadlines(recording TEXT PRIMARY KEY,a INTEGER,t INTEGER,p INTEGER);")?;
            let (origin, version) = identity(&tx)?;
            policy.execute(
                "INSERT INTO recovery_identity VALUES(1,?,?)",
                params![origin, version],
            )?;
            let mut q = tx.prepare("SELECT recording,deleted_at FROM deletions")?;
            let mut rows = q.query([])?;
            while let Some(row) = rows.next()? {
                policy.execute(
                    "INSERT INTO removals VALUES(?,?)",
                    params![
                        row.get::<_, rusqlite::types::Value>(0)?,
                        row.get::<_, rusqlite::types::Value>(1)?
                    ],
                )?;
            }
            let mut q=tx.prepare("SELECT s.recording,l.audio_until,l.text_until,l.profile_until FROM lifetimes l JOIN sessions s ON l.stream=s.id")?;
            let mut rows = q.query([])?;
            while let Some(row) = rows.next()? {
                policy.execute(
                    "INSERT INTO deadlines VALUES(?,?,?,?)",
                    params![
                        row.get::<_, rusqlite::types::Value>(0)?,
                        row.get::<_, rusqlite::types::Value>(1)?,
                        row.get::<_, rusqlite::types::Value>(2)?,
                        row.get::<_, rusqlite::types::Value>(3)?
                    ],
                )?;
            }
            policy.commit()?;
        }
        temp.as_file().sync_all()?;
        temp.persist_noclobber(out)?;
        Ok(())
    }
}

pub fn restore(backup: &Path, destination: &Path, key: &Path, policy: &Path) -> Result<()> {
    if !policy.is_file() {
        return Err("latest recovery policy required".into());
    }
    let parent = std::path::absolute(destination)?;
    let stage = tempfile::tempdir_in(parent.parent().ok_or("missing parent")?)?;
    let copy = stage.path().join("staged.db");
    snapshot(backup, &copy, key, true)?;
    {
        let mut ledger = encrypted(policy, key)?;
        let plan = ledger.transaction()?;
        let mut vault = Vault::open(&copy, key)?;
        let (id, version) = identity(&vault.0)?;
        let (expected, epoch) = identity(&plan)?;
        if id != expected || version > epoch {
            return Err("wrong or older policy".into());
        }
        let recordings = {
            let mut q = vault.0.prepare(
                "SELECT d.library,s.recording FROM sessions s JOIN devices d ON s.device=d.id",
            )?;
            q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (library, id) in recordings {
            if plan
                .query_row(
                    "SELECT 1 FROM removals WHERE recording=?",
                    [&id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some()
            {
                let impact = vault.preview(&library, &id)?;
                vault.delete(&library, &id, &impact.confirmation)?;
            } else {
                let deadlines = plan.query_row(
                    "SELECT a,t,p FROM deadlines WHERE recording=?",
                    [&id],
                    |r| {
                        Ok(Retention {
                            audio_until: r.get(0)?,
                            text_until: r.get(1)?,
                            profile_until: r.get(2)?,
                        })
                    },
                )?;
                vault.set_retention(&library, &id, deadlines)?;
            }
        }
        let mut q = plan.prepare("SELECT recording,deleted_at FROM removals")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            vault.0.execute(
                "INSERT OR IGNORE INTO deletions VALUES(?,?)",
                params![
                    r.get::<_, rusqlite::types::Value>(0)?,
                    r.get::<_, rusqlite::types::Value>(1)?
                ],
            )?;
        }
        vault.sweep()?;
        vault.rebuild_search()?;
        vault
            .0
            .execute("UPDATE recovery_identity SET revision=?", [epoch])?;
        if vault
            .0
            .query_row("PRAGMA foreign_key_check", [], |_| Ok(()))
            .optional()?
            .is_some()
            || vault
                .0
                .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?
                != "ok"
        {
            return Err("inconsistent recovered vault".into());
        }
    }
    // Windows requires write access to flush the staged file before publication.
    fs::OpenOptions::new().write(true).open(&copy)?.sync_all()?;
    tempfile::TempPath::try_from_path(copy)?.persist_noclobber(destination)?;
    Ok(())
}
