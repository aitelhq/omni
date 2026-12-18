use super::*;
use crate::capture::{encrypted, new_key};
use std::fs;

mod people_policy;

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
fn timed_finals_are_ordered_bounded_and_idempotent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut vault = fixture(dir.path())?;
    let id = vault.enqueue(&job())?;
    let (_, token) = claim(&mut vault, &dir.path().join("grant"))?;
    let timed = |revision, spans: &[(u64, u64)]| Submission {
        output: Output::Timed {
            text: "안녕 hello".into(),
            revision,
            words: spans
                .iter()
                .map(|&(start, end)| Word {
                    start,
                    end,
                    text: "word".into(),
                })
                .collect(),
        },
        ..output()
    };
    for invalid in [
        timed(0, &[]),
        timed(2, &[(0, 1)]),
        timed(2, &[(1, 4)]),
        timed(2, &[(2, 2)]),
        timed(2, &[(2, 3), (1, 2)]),
    ] {
        assert!(vault.complete(&id, &token, &invalid).is_err());
    }
    let valid = timed(3, &[(1, 2), (2, 3)]);
    vault.complete(&id, &token, &valid)?;
    vault.complete(&id, &token, &valid)?;
    assert!(vault.complete(&id, &token, &timed(4, &[(1, 3)])).is_err());
    let count: i64 = vault
        .0
        .query_row("SELECT COUNT(*) FROM result_index", [], |r| r.get(0))?;
    assert_eq!(count, 1);
    Ok(())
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

#[test]
fn overlapping_turns_stay_local_without_profile_or_index() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut v = fixture(root)?;
    let j = Job {
        operation: Operation::Diarize,
        ..job()
    };
    let id = v.enqueue(&j)?;
    let grant = root.join("grant");
    v.lease("demo", Operation::Diarize, 120, &grant)?;
    let lease: serde_json::Value = serde_json::from_slice(&fs::read(&grant)?)?;
    let token = lease["token"].as_str().unwrap();
    let batch = |items: &[(u64, u64, u8)]| Submission {
        output: Output::Turns {
            turns: items
                .iter()
                .map(|&(start, end, speaker)| Turn {
                    start,
                    end,
                    speaker,
                })
                .collect(),
        },
        ..output()
    };
    for invalid in [
        batch(&[(0, 2, 1)]),
        batch(&[(1, 4, 2)]),
        batch(&[(1, 2, 0)]),
        batch(&[(1, 2, 9)]),
        batch(&[(1, 3, 2), (2, 3, 2)]),
        batch(&[(2, 3, 1), (1, 2, 2)]),
    ] {
        assert!(v.complete(&id, token, &invalid).is_err());
    }
    let valid = batch(&[(1, 3, 1), (2, 3, 2)]);
    let mut raw = serde_json::to_value(&valid)?;
    raw["output"]["turns"][0]["embedding"] = serde_json::json!([0.25]);
    assert!(serde_json::from_value::<Submission>(raw).is_err());
    v.complete(&id, token, &valid)?;
    v.complete(&id, token, &valid)?;
    drop(v);
    let mut v = Vault::open(&root.join("capture.db"), &root.join("key"))?;
    let impact = v.preview("demo", "rec")?;
    assert_eq!((impact.artifacts, impact.index_entries), (1, 0));
    let (class, content): (String, String) = v.0.query_row(
        "SELECT class,content FROM artifacts WHERE id=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(class, "text");
    assert_eq!(content, serde_json::to_string(&valid)?);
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
fn dispatch_requires_an_exact_match_before_issuing_a_lease() -> Result<()> {
    use serde_json::json;
    let root = tempfile::tempdir()?;
    let mut vault = fixture(root.path())?;
    let earlier = vault.enqueue(&Job { start: 0, ..job() })?;
    let wanted = vault.enqueue(&job())?;
    let path = root.path().join("grant");
    let stream = json!({
        "version":1,"id":"speech","model":job().model,"operation":"transcribe",
        "input":"audio/pcm;s16le","output":"transcript.v1","languages":["ko","en"],
        "hardware":"cpu","modes":["live"]
    });
    let mut request = json!({
        "library":"demo","job_id":wanted,"mode":"live","languages":["ko","en"],
        "hardware":["cpu"],"adapters":[stream]
    });
    for (key, value) in [
        ("version", json!(2)),
        ("model", json!("other")),
        ("operation", json!("diarize")),
        ("input", json!("video")),
        ("output", json!("transcript.v2")),
        ("languages", json!(["en"])),
        ("hardware", json!("cuda")),
        ("modes", json!(["backfill"])),
    ] {
        let mut invalid = request.clone();
        invalid["adapters"][0][key] = value;
        let denied = vault.dispatch(&serde_json::from_value(invalid)?, 120, &path);
        assert!(
            denied
                .err()
                .unwrap()
                .to_string()
                .contains("unsupported capability")
        );
        assert!(!path.exists());
    }
    request["library"] = json!("other");
    assert!(
        vault
            .dispatch(&serde_json::from_value(request.clone())?, 120, &path)
            .is_err()
    );
    request["library"] = json!("demo");
    request["adapters"] = json!([stream, stream]);
    assert!(
        vault
            .dispatch(&serde_json::from_value(request.clone())?, 120, &path)
            .is_err()
    );
    assert_eq!(
        vault
            .0
            .query_row("SELECT sum(attempts) FROM jobs", [], |r| r.get::<_, u64>(0))?,
        0
    );
    request["adapters"][0]["id"] = json!("offline");
    request["adapters"][0]["modes"] = json!(["backfill"]);
    let choice = vault.dispatch(&serde_json::from_value(request.clone())?, 120, &path)?;
    assert_eq!(choice.adapter, "speech");
    let grant: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(grant["id"], wanted);
    assert_eq!(grant["dispatch"], serde_json::to_value(&choice)?);
    assert_eq!(
        vault.input(&wanted, grant["token"].as_str().unwrap())?,
        [3, 4, 5, 6]
    );
    request["job_id"] = json!(earlier);
    request["mode"] = json!("backfill");
    let backfill = vault.dispatch(
        &serde_json::from_value(request)?,
        120,
        &root.path().join("backfill"),
    )?;
    assert_eq!(backfill.adapter, "offline");
    Ok(())
}

#[test]
fn listening_tracks_attempts_holes_and_retention_without_secrets() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut v = fixture(tmp.path())?;
    let id = v.enqueue(&job())?;
    let (_, token) = claim(&mut v, &tmp.path().join("live"))?;
    let first = v.listening("demo", "rec")?;
    assert_eq!(first["committed"], serde_json::json!([[0, 4]]));
    assert_eq!(first["jobs"][0]["attempt"], 1);
    assert!(!first.to_string().contains(&token));
    assert!(!first.to_string().contains("lease_hash"));
    assert!(v.listening("other", "rec").is_err());
    v.0.execute("UPDATE jobs SET expires=1", [])?;
    assert_eq!(v.listening("demo", "rec")?["jobs"][0]["state"], "expired");
    let (_, new) = claim(&mut v, &tmp.path().join("retry"))?;
    v.complete(&id, &new, &output())?;
    v.0.execute("INSERT INTO chunks(stream,seq,first_sample,end_sample,pcm) VALUES('stream',3,9,10,x'0000')", [])?;
    let view = v.listening("demo", "rec")?;
    assert_eq!(view["committed"], serde_json::json!([[0, 4], [9, 10]]));
    assert_eq!(view["jobs"][0]["attempt"], 2);
    assert_eq!(view["jobs"][0]["result"]["output"]["text"], "hello");
    v.0.execute("UPDATE lifetimes SET text_until=1", [])?;
    assert!(v.listening("demo", "rec").is_err());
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
fn timeline_checks_each_object_and_rejects_stale_sessions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut v = fixture(dir.path())?;
    let mut login = |id: &str, lib: &str| -> Result<String> {
        let file = dir.path().join(id);
        v.add_reader(id, lib, &file)?;
        assert!(v.login(id, "wrong").is_err());
        v.login(id, &fs::read_to_string(file)?)
    };
    let local = login("reader", "demo")?;
    let foreign = login("guest", "another")?;
    let id = v.enqueue(&job())?;
    v.0.execute_batch("INSERT INTO sessions SELECT 'other','second',device,format,conversion,next_seq FROM sessions;
 UPDATE timeline_dates SET created=100;")?;
    v.with_reader(&foreign, |r| {
        assert_eq!(r.page(None, 1)?["items"], serde_json::json!([]));
        assert!(r.recording("rec").is_err());
        assert!(r.segment("rec", &id).is_err());
        for preview in [true, false] {
            assert!(r.audio("rec", 0, 2, preview).is_err())
        }
        Ok(())
    })?;
    v.with_reader(&local, |r| {
        let first = r.page(None, 1)?;
        let second = r.page(Some(serde_json::from_value(first["next"].clone())?), 1)?;
        assert_eq!(first["items"][0]["recording"], "rec");
        assert_eq!(second["items"][0]["recording"], "second");
        assert!(second["next"].is_null());
        assert_eq!(r.segment("rec", &id)?["id"], id);
        assert!(r.segment("second", &id).is_err());
        assert_eq!(r.audio("rec", 1, 3, false)?.2, [3, 4, 5, 6]);
        assert!(r.audio("rec", 1, 5, true).is_err());
        Ok(())
    })?;
    let preview = v.preview("demo", "rec")?;
    v.delete("demo", "rec", &preview.confirmation)?;
    assert!(
        v.with_reader(&local, |r| r.audio("rec", 1, 3, false))
            .is_err()
    );
    assert!(v.with_reader(&local, |r| r.recording("rec")).is_err());
    v.remove_reader("reader")?;
    assert!(v.with_reader(&local, |r| r.page(None, 1)).is_err());
    v.0.execute("UPDATE reader_sessions SET expires=0", [])?;
    assert!(v.with_reader(&foreign, |r| r.page(None, 1)).is_err());
    Ok(())
}

#[test]
fn search_tracks_revisions_ranges_and_grants() -> Result<()> {
    use search::Search;
    let dir = tempfile::tempdir()?;
    let mut v = fixture(dir.path())?;
    let mut account = |lib: &str| -> Result<String> {
        let path = dir.path().join(lib);
        v.add_reader(lib, lib, &path)?;
        v.login(lib, &fs::read_to_string(path)?)
    };
    let reader = account("demo")?;
    let foreign = account("private")?;
    let id = v.enqueue(&job())?;
    let (_, token) = claim(&mut v, &dir.path().join("grant"))?;
    v.complete(
        &id,
        &token,
        &Submission {
            output: Output::Timed {
                text: "인공 지능 Omni".into(),
                revision: 2,
                words: vec![
                    Word {
                        start: 1,
                        end: 2,
                        text: "인공지능".into(),
                    },
                    Word {
                        start: 2,
                        end: 3,
                        text: "Omni".into(),
                    },
                ],
            },
            ..output()
        },
    )?;
    let search = |query: &str| Search {
        query: query.to_string(),
        ..Search::default()
    };
    v.with_reader(&reader, |r| {
        assert_eq!(r.search(&search("인공지능"))?[0]["end"], 2);
        assert_eq!(r.search(&search("OMNI"))?[0]["start"], 2);
        assert_eq!(r.search(&search("지능omni"))?[0]["start"], 1);
        assert!(
            r.search(&Search {
                start: Some(2),
                ..search("인공")
            })?
            .is_empty()
        );
        assert!(
            r.search(&Search {
                speaker: Some("absent".into()),
                ..search("인공")
            })?
            .is_empty()
        );
        Ok(())
    })?;
    assert!(
        v.with_reader(&foreign, |r| r.search(&search("omni")))?
            .is_empty()
    );
    let next = v.enqueue(&Job {
        model: "fixture@2".into(),
        ..job()
    })?;
    let (_, token) = claim(&mut v, &dir.path().join("next"))?;
    v.complete(&next, &token, &output())?;
    assert!(
        v.with_reader(&reader, |r| r.search(&search("omni")))?
            .is_empty()
    );
    assert_eq!(v.rebuild_search()?, 1);
    assert_eq!(
        v.with_reader(&reader, |r| r.search(&search("hello")))?
            .len(),
        1
    );
    v.0.execute("UPDATE lifetimes SET text_until=1", [])?;
    assert_eq!(v.rebuild_search()?, 0);
    Ok(())
}

#[test]
fn summary_links_only_live_finals_and_cascades() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut v = fixture(dir.path())?;
    let key = dir.path().join("reader");
    v.add_reader("a", "demo", &key)?;
    let token = v.login("a", &fs::read_to_string(key)?)?;
    assert!(v.with_reader(&token, |r| r.summary("rec"))?.uncertain);
    for (i, text) in ["첫 회의입니다.", "Revised meeting."]
        .into_iter()
        .enumerate()
    {
        let id = v.enqueue(&Job {
            model: format!("test@{i}"),
            ..job()
        })?;
        let (_, lease) = claim(&mut v, &dir.path().join(format!("grant{i}")))?;
        v.complete(
            &id,
            &lease,
            &Submission {
                output: Output::Transcript { text: text.into() },
                ..output()
            },
        )?;
        assert_eq!(
            v.0.query_row("SELECT count(*) FROM summary_spans", [], |r| r
                .get::<_, u64>(0))?,
            0
        );
        let summary = v.with_reader(&token, |r| r.summary("rec"))?;
        assert!(!summary.uncertain);
        assert_eq!(summary.claims[0].text, text);
        assert_eq!(summary.claims[0].job, id);
    }
    let preview = v.preview("demo", "rec")?;
    v.delete("demo", "rec", &preview.confirmation)?;
    assert!(v.with_reader(&token, |r| r.summary("rec")).is_err());
    assert_eq!(
        v.0.query_row("SELECT count(*) FROM summary_spans", [], |r| r
            .get::<_, u64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn semantic_index_rechecks_access_after_inference_and_cascades() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut v = fixture(root)?;
    let key = root.join("reader");
    v.add_reader("a", "demo", &key)?;
    let token = v.login("a", &fs::read_to_string(key)?)?;
    let id = v.enqueue(&job())?;
    let (_, lease) = claim(&mut v, &root.join("lease"))?;
    v.complete(&id, &lease, &output())?;
    let vector = || {
        let mut v = vec![0.; 384];
        v[0] = 1.;
        v
    };
    let hits = v.retrieve(&token, "안녕", |texts| {
        assert_eq!(texts, ["안녕", "hello"]);
        Ok(vec![vector(), vector()])
    })?;
    assert_eq!(hits[0].source.job, id);
    assert_eq!(hits[0].score, 1.);
    let mut other = Vault::open(&root.join("capture.db"), &root.join("key"))?;
    let hits = v.retrieve(&token, "query", |texts| {
        assert_eq!(texts.len(), 1);
        let preview = other.preview("demo", "rec")?;
        other.delete("demo", "rec", &preview.confirmation)?;
        Ok(vec![vector()])
    })?;
    assert!(hits.is_empty());
    assert_eq!(
        v.0.query_row("SELECT count(*) FROM text_vectors", [], |r| r
            .get::<_, u64>(0))?,
        0
    );
    assert!(
        v.retrieve(&token, "test", |_| {
            other.remove_reader("a")?;
            Ok(vec![vector()])
        })
        .is_err()
    );
    Ok(())
}

#[test]
fn delegated_scope_is_bounded_expiring_and_audited_without_content() -> Result<()> {
    use integrations::{Issue, Scope};
    let dir = tempfile::tempdir()?;
    let mut v = fixture(dir.path())?;
    let file = dir.path().join("key2");
    v.add_reader("user", "demo", &file)?;
    let session = v.login("user", &fs::read_to_string(file)?)?;
    let req = |library: &str| Issue {
        library: library.into(),
        scopes: vec![Scope::Search],
        ttl: 30,
    };
    assert!(v.issue_integration(&session, req("other")).is_err());
    let grant = v.issue_integration(&session, req("demo"))?;
    let token = grant["token"].as_str().unwrap();
    assert!(v.with_reader(token, |r| r.recording("rec")).is_err());
    for scope in [Scope::Source, Scope::Metadata, Scope::Export] {
        assert!(
            v.integration(token, scope, |_| -> Result<()> {
                panic!("unexpected access")
            })
            .is_err()
        );
    }
    v.integration(token, Scope::Search, |r| {
        r.search(&search::Search {
            query: "private query".into(),
            ..Default::default()
        })
    })?;
    v.revoke_integration(&session, grant["id"].as_str().unwrap())?;
    assert!(v.integration(token, Scope::Search, |_| Ok(())).is_err());
    let next = v.issue_integration(&session, req("demo"))?;
    v.0.execute("UPDATE integrations SET expires=0", [])?;
    assert!(
        v.integration(next["token"].as_str().unwrap(), Scope::Search, |_| Ok(()))
            .is_err()
    );
    let events: String = v.0.query_row(
        "SELECT group_concat(event) FROM integration_audit",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(events, "issued,denied,denied,denied,search,revoked,issued");
    Ok(())
}

fn test_image(v: &mut Vault) -> Result<String> {
    use omni_protocol::visual::{Clock, Source};
    let mut data = vec![];
    let mut enc = png::Encoder::new(&mut data, 2, 1);
    enc.set_color(png::ColorType::Rgb);
    enc.write_header()?.write_image_data(&[0; 6])?;
    let clock = Clock {
        recording: "rec".into(),
        anchor_us: 500,
        anchor_frame: 1,
        until_us: 550,
    };
    v.attach_image(
        "demo",
        clock,
        521,
        Source::VideoFrame {
            presentation_us: 50,
        },
        &data,
    )
}

#[test]
fn ocr_checks_coordinates_scope_and_deletion_during_work() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut v = fixture(dir.path())?;
    test_image(&mut v)?;
    assert!(v.process_image("foreign", |_| panic!())?.is_none());
    let tsv = "level\tpage_num\tx\n5\t1\t1\t1\t1\t1\t0\t0\t2\t1\t90\t서울";
    assert!(
        v.process_image("demo", |_| Ok(tsv.replace("\t2\t", "\t3\t")))
            .is_err()
    );
    let mut operator = Vault::open(&dir.path().join("capture.db"), &dir.path().join("key"))?;
    assert!(
        v.process_image("demo", |bytes| {
            assert!(bytes.starts_with(b"\x89PNG"));
            let preview = operator.preview("demo", "rec")?;
            assert_eq!(preview.images, 1);
            operator.delete("demo", "rec", &preview.confirmation)?;
            Ok(tsv.into())
        })
        .is_err()
    );
    assert_eq!(
        v.0.query_row("SELECT count(*) FROM image_text", [], |r| r
            .get::<_, usize>(0))?,
        0
    );
    Ok(())
}

#[test]
fn visual_search_maps_offsets_and_hides_deleted_pixels() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut v = fixture(dir.path())?;
    let image = test_image(&mut v)?;
    let mut account = |name: &str| -> Result<String> {
        let path = dir.path().join(name);
        v.add_reader(name, name, &path)?;
        v.login(name, &fs::read_to_string(path)?)
    };
    let local = account("demo")?;
    let other = account("other")?;
    v.process_image("demo", |_| {
        Ok("level\tpage_num\tx\n5\t1\t1\t1\t1\t1\t0\t0\t2\t1\t90\t서울".into())
    })?;
    v.with_reader(&local, |r| {
        assert_eq!(r.visuals(None, Some("서 울"))?[0]["start"], 2);
        assert!(!r.image(&image)?.is_empty());
        Ok(())
    })?;
    assert!(v.with_reader(&other, |r| r.image(&image)).is_err());
    assert!(v.with_reader(&other, |r| r.visuals(None, None))?.is_empty());
    let impact = v.preview("demo", "rec")?;
    v.delete("demo", "rec", &impact.confirmation)?;
    assert!(v.with_reader(&local, |r| r.image(&image)).is_err());
    assert!(v.with_reader(&local, |r| r.visuals(None, None))?.is_empty());
    Ok(())
}

#[cfg(feature = "postgres")]
#[test]
#[ignore = "requires an isolated PostgreSQL instance"]
fn postgres_and_sqlite_contract() -> Result<()> {
    use crate::capture::managed::Managed;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let path = root.join("capture.db");
    let key = root.join("key");
    let config = fs::read(std::env::var("OMNI_TEST_MANAGED")?)?;
    let mut config: serde_json::Value = serde_json::from_slice(&config)?;
    config["namespace"] = serde_json::Value::String(random()?.to_string());
    let pg: Managed = serde_json::from_value(config)?;
    let mut v = fixture(root)?;
    v.add_reader("reader", "demo", &root.join("reader"))?;
    let session = v.login("reader", &fs::read_to_string(root.join("reader"))?)?;
    drop(v);
    pg.import(&path, &key)?;
    assert!(pg.import(&path, &key).is_err());
    let contract = |v: &mut Vault, file: &str| -> Result<Vec<u8>> {
        let id = v.enqueue(&job())?;
        let (_, token) = claim(v, &root.join(file))?;
        let bytes = v.input(&id, &token)?;
        let result = Submission {
            output: Output::Transcript {
                text: "서울 library".into(),
            },
            ..output()
        };
        v.complete(&id, &token, &result)?;
        v.complete(&id, &token, &result)?;
        assert!(v.listening("other", "rec").is_err());
        v.with_reader(&session, |r| {
            for q in ["서 울", "LIBRARY", "서울library"] {
                assert_eq!(
                    r.search(&search::Search {
                        query: q.into(),
                        ..Default::default()
                    })?
                    .len(),
                    1
                )
            }
            assert_eq!(r.audio("rec", 1, 3, false)?.2, bytes);
            Ok(())
        })?;
        Ok(bytes)
    };
    let standalone = contract(&mut Vault::open(&path, &key)?, "one")?;
    let managed = pg.run(&key, |v| contract(v, "two"))?;
    assert_eq!(standalone, managed);
    let manifest = |v: &mut Vault| -> Result<(u64, u64, String)> {
        let report = v.preview("demo", "rec")?;
        let pcm = v.with_reader(&session, |r| r.audio("rec", 0, 4, false))?.2;
        Ok((
            report.chunks,
            report.artifacts,
            hex::encode(ring::digest::digest(&ring::digest::SHA256, &pcm)),
        ))
    };
    let baseline = manifest(&mut Vault::open(&path, &key)?)?;
    assert_eq!(pg.run(&key, manifest)?, baseline);
    let rollback = root.join("rollback");
    pg.export(&key, &rollback)?;
    let mut copy = Vault::open(&rollback, &key)?;
    assert_eq!(manifest(&mut copy)?, baseline);
    assert_eq!(
        copy.with_reader(&session, |r| r.audio("rec", 1, 3, false))?
            .2,
        standalone
    );
    Ok(())
}

#[test]
fn older_backup_replays_deletion_and_failed_upgrades_publish_nothing() -> Result<()> {
    use crate::capture::{recovery::restore, snapshot};
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut v = fixture(root)?;
    let key = root.join("key");
    let backup = root.join("backup");
    let policy = root.join("policy");
    let dest = root.join("recovered");
    snapshot(&root.join("capture.db"), &backup, &key, false)?;
    let preview = v.preview("demo", "rec")?;
    v.delete("demo", "rec", &preview.confirmation)?;
    v.recovery_policy(&policy, &key)?;
    let broken = root.join("broken");
    fs::copy(&backup, &broken)?;
    encrypted(&broken, &key)?.pragma_update(None, "user_version", 999)?;
    assert!(restore(&broken, &dest, &key, &policy).is_err());
    assert!(!dest.exists());
    restore(&backup, &dest, &key, &policy)?;
    let mut restored = Vault::open(&dest, &key)?;
    assert!(restored.preview("demo", "rec").is_err());
    assert_eq!(
        restored
            .0
            .query_row("SELECT count(*) FROM deletions", [], |r| r.get::<_, i64>(0))?,
        1
    );
    assert_eq!(
        restored
            .0
            .query_row("SELECT count(*) FROM chunks", [], |r| r.get::<_, i64>(0))?,
        0
    );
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
