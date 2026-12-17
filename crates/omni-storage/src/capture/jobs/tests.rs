use super::*;
use crate::capture::{encrypted, new_key};
use std::fs;

fn fixture(root: &Path) -> Result<Vault> {
    let key = root.join("key");
    let path = root.join("capture.db");
    new_key(&key)?;
    // Simulate a version-one vault with real interleaved PCM split over two chunks.
    let db = encrypted(&path, &key)?;
    db.execute_batch(include_str!("../../../migrations/capture.sql"))?;
    db.execute_batch(r#"
    INSERT INTO devices VALUES ('d','demo',x'00',0,1024,8);
    INSERT INTO sessions VALUES ('stream','rec','d','{"version":1,"encoding":"s16le","channels":1,"sample_rate_hz":48000,"max_payload_bytes":4096}','none',2);
    INSERT INTO chunks VALUES('stream',0,0,2,x'01020304'),('stream',1,2,4,x'05060708');
    "#)?;
    drop(db);
    Vault::open(&path, &key)
}
fn job() -> Job {
    Job {
        library: "demo".into(),
        recording: "rec".into(),
        start: 1,
        end: 3,
        operation: Operation::Transcribe,
        model: "fixture@1".into(),
        config_digest: "a".repeat(64),
    }
}
fn output() -> Submission {
    Submission {
        library: "demo".into(),
        recording: "rec".into(),
        start: 1,
        end: 3,
        output: Output::Transcript {
            text: "hello".into(),
        },
    }
}
fn claim(v: &mut Vault, path: &Path) -> Result<(String, String)> {
    let id = v.lease("demo", Operation::Transcribe, 120, path)?;
    let lease: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
    Ok((id, lease["token"].as_str().unwrap().into()))
}

#[test]
fn retries_across_restart_and_rejects_bad_results() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut v = fixture(root)?;
    let id = v.enqueue(&job())?;
    assert_eq!(v.enqueue(&job())?, id);
    assert!(v.enqueue(&Job { end: 5, ..job() }).is_err());
    assert!(
        v.enqueue(&Job {
            library: "other".into(),
            ..job()
        })
        .is_err()
    );
    let (_, old) = claim(&mut v, &root.join("old"))?;
    assert!(claim(&mut v, &root.join("double")).is_err());
    v.0.execute("UPDATE jobs SET expires=unixepoch()-1", [])?;
    drop(v);
    let mut v = Vault::open(&root.join("capture.db"), &root.join("key"))?;
    assert!(v.input(&id, &old).is_err());
    let (reclaimed, token) = claim(&mut v, &root.join("new"))?;
    assert_eq!(id, reclaimed);
    assert_eq!(v.input(&id, &token)?, [3, 4, 5, 6]);
    assert!(v.complete(&id, &old, &output()).is_err());
    for bad in [
        Submission {
            start: 0,
            ..output()
        },
        Submission {
            library: "other".into(),
            ..output()
        },
        Submission {
            recording: "other".into(),
            ..output()
        },
        Submission {
            output: Output::Speaker { label: "a".into() },
            ..output()
        },
    ] {
        assert!(v.complete(&id, &token, &bad).is_err())
    }
    v.complete(&id, &token, &output())?;
    v.complete(&id, &token, &output())?;
    assert!(v.input(&id, &token).is_err());
    assert!(
        v.complete(
            &id,
            &token,
            &Submission {
                output: Output::Transcript {
                    text: "different".into()
                },
                ..output()
            }
        )
        .is_err()
    );
    let report = v.preview("demo", "rec")?;
    assert_eq!(
        (report.artifacts, report.index_entries, report.active_jobs),
        (1, 1, 0)
    );
    Ok(())
}

fn derived(v: &mut Vault, root: &Path) -> Result<()> {
    let id = v.enqueue(&job())?;
    let (_, token) = claim(v, &root.join("grant"))?;
    v.complete(&id, &token, &output())?;
    v.0.execute(
        "INSERT INTO artifacts VALUES ('copy',?1,?1,'text','derived text')",
        [&id],
    )?;
    v.0.execute(
        "INSERT INTO artifacts VALUES ('profile',?,NULL,'profile','synthetic profile')",
        [id],
    )?;
    Ok(())
}

#[test]
fn delete_cancels_pending_work_and_purges_lineage() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut v = fixture(tmp.path())?;
    let stale = v.preview("demo", "rec")?;
    derived(&mut v, tmp.path())?;
    v.enqueue(&Job {
        model: "other".into(),
        ..job()
    })?;
    let (id, token) = claim(&mut v, &tmp.path().join("active"))?;
    assert!(v.delete("demo", "rec", &stale.confirmation).is_err());
    let impact = v.preview("demo", "rec")?;
    assert_eq!(
        (impact.artifacts, impact.active_jobs, impact.chunks),
        (3, 1, 2)
    );
    v.delete("demo", "rec", &impact.confirmation)?;
    assert!(v.complete(&id, &token, &output()).is_err());
    assert!(v.input(&id, &token).is_err());
    assert!(v.enqueue(&job()).is_err());
    for table in [
        "jobs",
        "chunks",
        "sessions",
        "result_index",
        "artifacts",
        "lifetimes",
    ] {
        let sql = format!("SELECT count(*) FROM {table}");
        assert_eq!(v.0.query_row(&sql, [], |r| r.get::<_, u64>(0))?, 0);
    }
    assert_eq!(
        v.0.query_row("SELECT count(*) FROM deletions", [], |r| r.get::<_, u64>(0))?,
        1
    );
    Ok(())
}

#[test]
fn expire_independent_classes_without_resurrection() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut v = fixture(tmp.path())?;
    derived(&mut v, tmp.path())?;
    v.set_retention(
        "demo",
        "rec",
        Retention {
            audio_until: Some(1),
            text_until: None,
            profile_until: None,
        },
    )?;
    let impact = v.preview("demo", "rec")?;
    assert!(!impact.playback_available);
    assert_eq!(
        (impact.pcm_bytes, impact.artifacts, impact.index_entries),
        (0, 3, 1)
    );
    assert!(require_audio(&v.0, "stream").is_err());
    v.set_retention(
        "demo",
        "rec",
        Retention {
            audio_until: None,
            text_until: None,
            profile_until: Some(1),
        },
    )?;
    assert_eq!(v.preview("demo", "rec")?.artifacts, 2);
    v.set_retention(
        "demo",
        "rec",
        Retention {
            audio_until: None,
            text_until: Some(1),
            profile_until: None,
        },
    )?;
    let impact = v.preview("demo", "rec")?;
    assert_eq!((impact.artifacts, impact.index_entries), (0, 0));
    assert!(!impact.playback_available);
    Ok(())
}

#[test]
fn interrupted_archive_keeps_pcm_and_retries_without_changing_ranges() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut v = fixture(tmp.path())?;
    for i in 0..2 {
        v.0.execute(
            "UPDATE chunks SET first_sample=?1*480,end_sample=(?1+1)*480,pcm=?2 WHERE seq=?1",
            rusqlite::params![i, vec![i as u8; 960]],
        )?;
    }
    v.0.execute_batch("CREATE TRIGGER interrupt AFTER UPDATE OF codec ON chunks WHEN new.seq=1 BEGIN SELECT RAISE(ABORT,'interrupted'); END;")?;
    assert!(v.archive("demo", "rec").is_err());
    let row: (String, Vec<u8>) =
        v.0.query_row("SELECT codec,pcm FROM chunks WHERE seq=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    assert_eq!(row, ("pcm".into(), vec![1; 960]));
    v.0.execute_batch("DROP TRIGGER interrupt")?;
    assert_eq!(v.archive("demo", "rec")?, 1);
    assert_eq!(v.archive("demo", "rec")?, 0);
    v.enqueue(&Job {
        start: 479,
        end: 481,
        ..job()
    })?;
    let (id, token) = claim(&mut v, &tmp.path().join("lease"))?;
    assert_eq!(v.input(&id, &token)?, [0, 0, 1, 1]);
    Ok(())
}
