use super::*;
use crate::capture::{
    jobs::people::{Consent, Decision, Scope},
    snapshot,
};

fn event(person: &str, decision: Decision) -> Consent {
    Consent {
        library: "demo".into(),
        participant: person.into(),
        scope: Scope::VoiceProfileAndMatching,
        evidence: "receipt-7".into(),
        previous: None,
        decision,
    }
}

fn turn() -> Turn {
    Turn {
        start: 1,
        end: 2,
        speaker: 1,
    }
}

fn diarize(v: &mut Vault, root: &Path, recording: &str) -> Result<String> {
    let id = v.enqueue(&Job {
        recording: recording.into(),
        operation: Operation::Diarize,
        ..job()
    })?;
    let file = root.join(recording);
    v.lease("demo", Operation::Diarize, 120, &file)?;
    let lease: serde_json::Value = serde_json::from_slice(&fs::read(file)?)?;
    v.complete(
        &id,
        lease["token"].as_str().unwrap(),
        &Submission {
            recording: recording.into(),
            output: Output::Turns {
                turns: vec![
                    Turn { end: 3, ..turn() },
                    Turn {
                        start: 2,
                        end: 3,
                        speaker: 2,
                    },
                ],
            },
            ..output()
        },
    )?;
    Ok(id)
}

#[test]
fn local_turns_do_not_authorize_profiles() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut v = fixture(dir.path())?;
    let job = diarize(&mut v, dir.path(), "rec")?;
    assert_eq!(v.consent_status("demo", "p")?["allowed"], false);
    assert!(
        v.begin_profile("demo", "p", "unknown", &job, &turn(), "v1")
            .is_err()
    );
    let declined = v.record_consent(&event("p", Decision::Decline))?;
    assert!(
        v.begin_profile("demo", "p", &declined, &job, &turn(), "v1")
            .is_err()
    );
    let mut allow = event("p", Decision::Allow);
    assert!(v.record_consent(&allow).is_err());
    allow.previous = Some(declined);
    let grant = v.record_consent(&allow)?;
    assert_eq!(v.consent_status("demo", "p")?["evidence"], "receipt-7");
    assert_eq!(v.consent_status("elsewhere", "p")?["allowed"], false);
    assert!(
        v.begin_profile("demo", "other", &grant, &job, &turn(), "v1")
            .is_err()
    );
    assert!(
        v.begin_profile("elsewhere", "p", &grant, &job, &turn(), "v1")
            .is_err()
    );
    assert!(
        v.begin_profile("demo", "p", &grant, &job, &Turn { end: 3, ..turn() }, "v1")
            .is_err()
    );
    let preview = v.preview("demo", "rec")?;
    assert_eq!(
        (
            preview.artifacts,
            preview.voice_profiles,
            preview.voice_matches
        ),
        (1, 0, 0)
    );
    Ok(())
}

#[test]
fn withdrawal_revokes_both_sides_and_rejects_delayed_writes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut v = fixture(root)?;
    v.0.execute_batch("INSERT INTO sessions SELECT 's2','rec2',device,format,conversion,next_seq FROM sessions;
        INSERT INTO chunks(stream,seq,first_sample,end_sample,pcm) SELECT 's2',seq,first_sample,end_sample,pcm FROM chunks;
        UPDATE devices SET used=16;
        INSERT INTO devices VALUES ('d2','other',x'01',0,1024,0);")?;
    let first = diarize(&mut v, root, "rec")?;
    let second = diarize(&mut v, root, "rec2")?;
    let a = v.record_consent(&event("a", Decision::Allow))?;
    let b = v.record_consent(&event("b", Decision::Allow))?;
    let foreign = v.record_consent(&Consent {
        library: "other".into(),
        ..event("a", Decision::Allow)
    })?;
    assert!(
        v.begin_profile("other", "a", &foreign, &first, &turn(), "v1")
            .is_err()
    );
    let left = v.begin_profile("demo", "a", &a, &first, &turn(), "v1")?;
    let pending = v.begin_profile("demo", "a", &a, &first, &turn(), "v2")?;
    let right = v.begin_profile("demo", "b", &b, &second, &turn(), "v1")?;
    people::finish_profile(&v.0, &left, b"fixture-a")?;
    people::finish_profile(&v.0, &right, b"fixture-b")?;
    assert!(v.begin_match("other", &left, &right).is_err());
    let incompatible = v.begin_profile("demo", "b", &b, &second, &turn(), "v3")?;
    people::finish_profile(&v.0, &incompatible, b"fixture-c")?;
    assert!(v.begin_match("demo", &left, &incompatible).is_err());
    let done = v.begin_match("demo", &left, &right)?;
    v.finish_match(&done, 0.4)?;
    let running = v.begin_match("demo", &right, &left)?;
    let worker = Vault::open(&root.join("capture.db"), &root.join("key"))?;
    assert!(worker.match_active(&running)?);
    assert_eq!(v.preview("demo", "rec")?.voice_matches, 2);
    let withdrawn = v.record_consent(&event("a", Decision::Withdraw))?;
    assert!(!worker.match_active(&running)?);
    assert!(
        !worker.consent_status("demo", "a")?["allowed"]
            .as_bool()
            .unwrap()
    );
    assert_eq!(worker.consent_status("other", "a")?["allowed"], true);
    let preview = v.preview("demo", "rec")?;
    assert_eq!(
        (
            preview.artifacts,
            preview.voice_profiles,
            preview.voice_matches
        ),
        (1, 0, 0)
    );
    assert_eq!(v.preview("demo", "rec2")?.voice_profiles, 2);
    assert!(v.record_consent(&event("a", Decision::Allow)).is_err());
    let new = v.record_consent(&Consent {
        previous: Some(withdrawn),
        ..event("a", Decision::Allow)
    })?;
    assert_ne!(a, new);
    assert!(worker.finish_match(&running, 0.9).is_err());
    assert!(people::finish_profile(&worker.0, &pending, b"late").is_err());
    assert!(
        v.begin_profile("demo", "a", &a, &first, &turn(), "v1")
            .is_err()
    );
    assert!(v.begin_match("demo", &left, &right).is_err());
    Ok(())
}

#[test]
fn restore_resets_permission_and_retention_blocks_late_results() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut v = fixture(root)?;
    let job = diarize(&mut v, root, "rec")?;
    let id = v.record_consent(&event("a", Decision::Allow))?;
    let ticket = v.begin_profile("demo", "a", &id, &job, &turn(), "v1")?;
    let key = root.join("key");
    snapshot(&root.join("capture.db"), &root.join("backup"), &key, false)?;
    v.set_retention(
        "demo",
        "rec",
        Retention {
            audio_until: None,
            text_until: None,
            profile_until: Some(1),
        },
    )?;
    assert!(people::finish_profile(&v.0, &ticket, b"late").is_err());
    assert!(
        v.begin_profile("demo", "a", &id, &job, &turn(), "v1")
            .is_err()
    );
    v.record_consent(&event("a", Decision::Withdraw))?;
    snapshot(&root.join("backup"), &root.join("restored"), &key, true)?;
    let mut copy = Vault::open(&root.join("restored"), &key)?;
    assert_eq!(
        copy.consent_status("demo", "a")?["decision"],
        "restore_reset"
    );
    assert_eq!(copy.preview("demo", "rec")?.voice_profiles, 0);
    assert!(people::finish_profile(&copy.0, &ticket, b"late").is_err());
    Ok(())
}

#[test]
fn deletion_removes_profile_without_revoking_library_consent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut v = fixture(dir.path())?;
    let job = diarize(&mut v, dir.path(), "rec")?;
    let id = v.record_consent(&event("p", Decision::Allow))?;
    let old = v.preview("demo", "rec")?;
    let ticket = v.begin_profile("demo", "p", &id, &job, &turn(), "v1")?;
    people::finish_profile(&v.0, &ticket, b"fixture")?;
    assert!(v.delete("demo", "rec", &old.confirmation).is_err());
    let preview = v.preview("demo", "rec")?;
    assert_eq!(preview.voice_profiles, 1);
    v.delete("demo", "rec", &preview.confirmation)?;
    assert_eq!(
        v.0.query_row("SELECT count(*) FROM voice_profiles", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert_eq!(v.consent_status("demo", "p")?["allowed"], true);
    Ok(())
}

fn voice_fixture(root: &Path) -> Result<(Vault, people::EmbeddingRequest)> {
    let mut v = fixture(root)?;
    v.0.execute_batch(
        "DELETE FROM chunks;
        INSERT INTO chunks(stream,seq,first_sample,end_sample,pcm)
            VALUES('stream',0,0,192000,zeroblob(384000));
        UPDATE devices SET quota=400000,used=384000;",
    )?;
    let id = v.enqueue(&Job {
        start: 0,
        end: 192000,
        operation: Operation::Diarize,
        ..job()
    })?;
    let path = root.join("diar");
    v.lease("demo", Operation::Diarize, 120, &path)?;
    let raw: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
    v.complete(
        &id,
        raw["token"].as_str().unwrap(),
        &Submission {
            start: 0,
            end: 192000,
            output: Output::Turns {
                turns: vec![
                    Turn {
                        speaker: 1,
                        start: 0,
                        end: 192000,
                    },
                    Turn {
                        speaker: 2,
                        start: 180000,
                        end: 192000,
                    },
                ],
            },
            ..output()
        },
    )?;
    let grant = v.record_consent(&event("p", Decision::Allow))?;
    Ok((
        v,
        people::EmbeddingRequest {
            job: id,
            library: "demo".into(),
            participant: "p".into(),
            grant,
            turn: Turn {
                speaker: 1,
                start: 4800,
                end: 148800,
            },
        },
    ))
}

fn unit_vector() -> Vec<u8> {
    let mut bytes = vec![0; people::DIMENSIONS * 4];
    bytes[..4].copy_from_slice(&1f32.to_le_bytes());
    bytes
}

#[test]
fn extraction_rechecks_withdrawal_before_publish() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut v, req) = voice_fixture(dir.path())?;
    let mut operator = Vault::open(&dir.path().join("capture.db"), &dir.path().join("key"))?;
    let result = v.extract_voice(&req, |pcm, rate, channels| {
        assert_eq!((pcm.len(), rate, channels), (288000, 48000, 1));
        let previous = operator.record_consent(&event("p", Decision::Withdraw))?;
        operator.record_consent(&Consent {
            previous: Some(previous),
            ..event("p", Decision::Allow)
        })?;
        Ok(unit_vector())
    });
    assert!(result.is_err());
    assert_eq!(v.preview("demo", "rec")?.voice_profiles, 0);
    assert!(
        v.extract_voice(&req, |_, _, _| panic!("expired grant"))
            .is_err()
    );
    Ok(())
}

#[test]
fn extraction_is_idempotent_and_tracks_source_even_with_competing_workers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut v, mut req) = voice_fixture(dir.path())?;
    for end in [148799, 192000] {
        req.turn.end = end;
        assert!(
            v.extract_voice(&req, |_, _, _| panic!("ineligible span"))
                .is_err()
        );
    }
    req.turn.end = 148800;
    for bad in [
        vec![0; 12],
        vec![0; 768],
        f32::NAN.to_le_bytes().repeat(192),
    ] {
        assert!(v.extract_voice(&req, |_, _, _| Ok(bad)).is_err());
    }
    assert!(
        v.extract_voice(&req, |_, _, _| Err("quality".into()))
            .is_err()
    );
    assert_eq!(v.preview("demo", "rec")?.voice_profiles, 0);
    let mut other = Vault::open(&dir.path().join("capture.db"), &dir.path().join("key"))?;
    let winner = v.extract_voice(&req, |_, _, _| {
        let first = other.extract_voice(&req, |_, _, _| Ok(unit_vector()))?;
        assert!(!first.reused);
        Ok(unit_vector())
    })?;
    assert!(winner.reused);
    let again = v.extract_voice(&req, |_, _, _| panic!("duplicate inference"))?;
    assert_eq!(again.id, winner.id);
    assert_eq!(v.preview("demo", "rec")?.voice_profiles, 1);
    v.0.query_row("SELECT 1 FROM voice_profiles WHERE id=? AND model=? AND job=? AND grant_id=? AND speaker=1 AND first_sample=4800 AND end_sample=148800 AND length(embedding)=768",
        params![winner.id,people::MODEL,req.job,req.grant], |_|Ok(()))?;
    Ok(())
}

#[test]
fn suggestions_are_scoped_to_live_compatible_profiles() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut v, req) = voice_fixture(dir.path())?;
    let first = v.extract_voice(&req, |_, _, _| Ok(unit_vector()))?.id;
    v.0.execute_batch("INSERT INTO devices VALUES ('other-device','private',x'02',0,1024,0);")?;
    for (id, library, device, model) in [
        ("second", "demo", "d", people::MODEL),
        ("incompatible", "demo", "d", "different@revision"),
        ("foreign", "private", "other-device", people::MODEL),
    ] {
        let grant = v.record_consent(&Consent {
            library: library.into(),
            ..event(id, Decision::Allow)
        })?;
        v.0.execute("INSERT INTO sessions SELECT ?1,?1,?2,format,conversion,next_seq FROM sessions WHERE id='stream'",[id,device])?;
        v.0.execute("INSERT INTO jobs(id,stream,first_sample,end_sample,operation,model,config_digest,state)
            SELECT ?1,?1,first_sample,end_sample,operation,model,config_digest,state FROM jobs WHERE id=?2",
            params![id,req.job])?;
        v.0.execute("INSERT INTO voice_profiles(id,grant_id,job,speaker,first_sample,end_sample,model,embedding)
            VALUES(?1,?2,?1,1,4800,148800,?3,?4)", params![id,grant,model,unit_vector()])?;
    }
    let out = v.voice_groups("demo")?;
    assert_eq!(out.suggested.len(), 1);
    assert!(out.unlinked.is_empty());
    assert_eq!(out.suggested[0].profiles, [first.clone(), "second".into()]);
    assert_eq!(out.suggested[0].recordings, 2);
    let other = v.voice_groups("private")?;
    assert!(other.suggested.is_empty());
    assert_eq!(other.unlinked, ["foreign"]);
    assert!(v.voice_groups("unknown")?.unlinked.is_empty());
    v.record_consent(&event("second", Decision::Withdraw))?;
    assert_eq!(v.voice_groups("demo")?.unlinked, [first]);
    v.0.execute(
        "UPDATE lifetimes SET profile_until=1 WHERE stream='stream'",
        [],
    )?;
    let expired = v.voice_groups("demo")?;
    assert!(expired.unlinked.is_empty() && expired.suggested.is_empty());
    Ok(())
}

fn review_fixture(root: &Path) -> Result<(Vault, Vec<String>)> {
    let (mut v, req) = voice_fixture(root)?;
    v.extract_voice(&req, |_, _, _| Ok(unit_vector()))?;
    v.0.execute_batch(
        "INSERT INTO sessions SELECT 's2','rec2',device,format,conversion,next_seq FROM sessions;
        INSERT INTO chunks(stream,seq,first_sample,end_sample,pcm)
        SELECT 's2',seq,first_sample,end_sample,pcm FROM chunks;
        UPDATE devices SET quota=800000,used=768000;",
    )?;
    let id = v.enqueue(&Job {
        start: 0,
        end: 192000,
        recording: "rec2".into(),
        operation: Operation::Diarize,
        ..job()
    })?;
    let path = root.join("lease2");
    v.lease("demo", Operation::Diarize, 120, &path)?;
    let raw: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
    v.complete(
        &id,
        raw["token"].as_str().unwrap(),
        &Submission {
            start: 0,
            end: 192000,
            recording: "rec2".into(),
            output: Output::Turns {
                turns: vec![Turn {
                    speaker: 1,
                    start: 0,
                    end: 192000,
                }],
            },
            ..output()
        },
    )?;
    let grant = v.record_consent(&event("q", Decision::Allow))?;
    v.extract_voice(
        &people::EmbeddingRequest {
            participant: "q".into(),
            job: id,
            grant,
            ..req
        },
        |_, _, _| Ok(unit_vector()),
    )?;
    let groups = v.review_voices("demo")?;
    assert_eq!(groups.len(), 1);
    assert!(groups[0].name.is_none());
    let ids = groups[0]
        .clips
        .iter()
        .map(|c| c.id.clone())
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), 2);
    Ok((v, ids))
}

#[test]
fn review_confirms_exact_clips_across_recordings_and_survives_restart() -> Result<()> {
    use people::review::Confirmation;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut v, ids) = review_fixture(root)?;
    let confirm = || Confirmation {
        profiles: ids.clone(),
        name: "진우 Alex".into(),
    };
    assert!(v.review_voices("other")?.is_empty());
    assert!(v.review_audio("other", &ids[0]).is_err());
    assert!(v.confirm_voice("other", confirm()).is_err());
    assert!(
        v.confirm_voice(
            "demo",
            Confirmation {
                profiles: ids[..1].to_vec(),
                ..confirm()
            }
        )
        .is_err()
    );
    assert!(
        v.confirm_voice(
            "demo",
            Confirmation {
                name: "   ".into(),
                ..confirm()
            }
        )
        .is_err()
    );
    let (rate, channels, pcm) = v.review_audio("demo", &ids[0])?;
    assert_eq!((rate, channels, pcm.len()), (48000, 1, 288000));
    v.confirm_voice("demo", confirm())?;
    assert!(v.confirm_voice("demo", confirm()).is_err());
    drop(v);
    let mut v = Vault::open(&root.join("capture.db"), &root.join("key"))?;
    assert_eq!(
        v.review_voices("demo")?[0].name.as_deref(),
        Some("진우 Alex")
    );
    for rec in ["rec", "rec2"] {
        let names = &v.listening("demo", rec)?["voice_names"];
        assert_eq!(names[0]["name"], "진우 Alex");
        assert_eq!(names[0]["start"], 4800);
        assert_eq!(names[0]["end"], 148800);
    }
    v.record_consent(&event("p", Decision::Withdraw))?;
    assert_eq!(v.review_voices("demo")?[0].clips.len(), 1);
    assert_eq!(
        v.listening("demo", "rec")?["voice_names"],
        serde_json::json!([])
    );
    v.record_consent(&event("q", Decision::Withdraw))?;
    assert!(v.review_voices("demo")?.is_empty());
    assert!(ids.iter().all(|id| v.review_audio("demo", id).is_err()));
    assert_eq!(
        v.0.query_row("SELECT COUNT(*) FROM voice_edits", [], |r| r
            .get::<_, usize>(0))?,
        0
    );
    Ok(())
}

#[test]
fn expired_sources_block_playback_and_stale_confirmation_before_sweep() -> Result<()> {
    use people::review::Confirmation;
    for field in ["audio_until", "text_until", "profile_until"] {
        let dir = tempfile::tempdir()?;
        let (mut v, ids) = review_fixture(dir.path())?;
        v.0.execute(&format!("UPDATE lifetimes SET {field}=1"), [])?;
        assert!(v.review_voices("demo")?.is_empty());
        assert!(v.review_audio("demo", &ids[0]).is_err());
        assert!(
            v.confirm_voice(
                "demo",
                Confirmation {
                    profiles: ids,
                    name: "Alex".into()
                }
            )
            .is_err()
        );
    }
    Ok(())
}

use people::review::{Correction, ReviewGroup, Selection};

fn select(g: &ReviewGroup) -> Selection {
    Selection {
        decision: g.decision.clone(),
        profiles: g.clips.iter().map(|c| c.id.clone()).collect(),
    }
}

#[test]
fn corrections_are_atomic_and_scoped_to_exact_clips() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut v, ids) = review_fixture(dir.path())?;
    v.confirm_voice(
        "demo",
        people::review::Confirmation {
            profiles: ids,
            name: "Alex".into(),
        },
    )?;
    // Independent speech in the same recording and slot.
    v.0.execute_batch("INSERT INTO voice_profiles(id,grant_id,job,speaker,first_sample,end_sample,model,embedding)
        SELECT 'other',p.grant_id,p.job,p.speaker,150000,174000,p.model,p.embedding FROM voice_profiles p
        JOIN jobs j ON j.id=p.job WHERE j.stream='stream'")?;
    v.confirm_voice(
        "demo",
        people::review::Confirmation {
            profiles: vec!["other".into()],
            name: "Kim".into(),
        },
    )?;
    let groups = v.review_voices("demo")?;
    let alex = groups.iter().find(|g| g.clips.len() == 2).unwrap();
    let kim = groups.iter().find(|g| g.clips.len() == 1).unwrap();
    let id = alex
        .clips
        .iter()
        .find(|c| c.recording == "rec2")
        .unwrap()
        .id
        .clone();
    let mv = |clip: String| Correction::Move {
        source: select(alex),
        target: select(kim),
        clip,
    };
    assert!(v.correct_voice("other", mv(id.clone())).is_err());
    assert!(v.correct_voice("demo", mv("other".into())).is_err());
    v.correct_voice("demo", mv(id.clone()))?;
    assert!(v.correct_voice("demo", mv(id.clone())).is_err());
    let names = v.listening("demo", "rec")?;
    assert_eq!(names["voice_names"][0]["name"], "Alex");
    assert_eq!(names["voice_names"][1]["name"], "Kim");
    assert_eq!(
        v.listening("demo", "rec2")?["voice_names"][0]["name"],
        "Kim"
    );
    let groups = v.review_voices("demo")?;
    let pair = groups.iter().find(|g| g.clips.len() == 2).unwrap();
    let split = |clips| Correction::Split {
        source: select(pair),
        clips,
        name: "Lee".into(),
    };
    for invalid in [vec![], vec![id.clone(), id.clone()], select(pair).profiles] {
        assert!(v.correct_voice("demo", split(invalid)).is_err());
    }
    v.correct_voice("demo", split(vec![id.clone()]))?;
    let groups = v.review_voices("demo")?;
    assert_eq!(groups.len(), 3);
    let lee = groups
        .iter()
        .find(|g| g.name.as_deref() == Some("Lee"))
        .unwrap();
    v.correct_voice(
        "demo",
        Correction::Merge {
            source: select(groups.iter().find(|g| g.name == alex.name).unwrap()),
            target: select(lee),
        },
    )?;
    assert_eq!(v.listening("demo", "rec")?["voice_names"][0]["name"], "Lee");
    let preview = v.preview("demo", "rec")?;
    v.delete("demo", "rec", &preview.confirmation)?;
    assert_eq!(v.voice_groups("demo")?.confirmed, vec![vec![id]]);
    assert_eq!(v.review_voices("demo")?[0].name.as_deref(), Some("Lee"));
    assert_eq!(
        v.0.query_row("SELECT count(*) FROM voice_edits", [], |r| r
            .get::<_, usize>(0))?,
        1
    );
    Ok(())
}

#[test]
fn rerun_remaps_slots_once_and_quarantines_shifted_spans() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut v, mut req) = voice_fixture(dir.path())?;
    let old = v.extract_voice(&req, |_, _, _| Ok(unit_vector()))?.id;
    v.confirm_voice(
        "demo",
        people::review::Confirmation {
            profiles: vec![old.clone()],
            name: "Lee".into(),
        },
    )?;
    req.job = v.enqueue(&Job {
        start: 0,
        end: 192000,
        operation: Operation::Diarize,
        model: "replay@2".into(),
        ..job()
    })?;
    let path = dir.path().join("replay");
    v.lease("demo", Operation::Diarize, 120, &path)?;
    let raw: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
    v.complete(
        &req.job,
        raw["token"].as_str().unwrap(),
        &Submission {
            start: 0,
            end: 192000,
            output: Output::Turns {
                turns: vec![Turn {
                    speaker: 3,
                    start: 0,
                    end: 192000,
                }],
            },
            ..output()
        },
    )?;
    req.turn.speaker = 3;
    let current = v.extract_voice(&req, |_, _, _| Ok(unit_vector()))?.id;
    assert!(v.review_audio("demo", &old).is_err());
    req.turn.start += 200;
    req.turn.end += 200;
    let shifted = v.extract_voice(&req, |_, _, _| Ok(unit_vector()))?.id;
    let result = v.voice_groups("demo")?;
    assert_eq!(result.confirmed, vec![vec![current]]);
    assert_eq!(result.needs_review, [shifted]);
    assert!(result.unlinked.is_empty() && result.suggested.is_empty());
    let pending = v.review_voices("demo")?.remove(0);
    assert!(pending.needs_review && pending.name.is_none());
    let names = v.listening("demo", "rec")?;
    let rows = names["voice_names"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["speaker"], 3);
    assert_eq!(rows[0]["name"], "Lee");
    Ok(())
}

#[test]
fn legacy_names_migrate_once_and_conflicting_edits_require_review() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (v, _) = review_fixture(root)?;
    v.0.execute_batch("CREATE TABLE voice_names(profile TEXT PRIMARY KEY,decision TEXT,name TEXT,confirmed_at INTEGER);
        INSERT INTO voice_names SELECT id,'original','Lee',123 FROM voice_profiles;")?;
    drop(v);
    let open = || Vault::open(&root.join("capture.db"), &root.join("key"));
    let v = open()?;
    assert!(!v.0.table_exists(None, "voice_names")?);
    assert_eq!(v.voice_groups("demo")?.confirmed[0].len(), 2);
    v.0.execute_batch(
        "INSERT INTO voice_edits SELECT stream,grant_id,first_sample,end_sample,'second','Kim',124
        FROM voice_edits WHERE stream='stream'",
    )?;
    drop(v);
    let mut v = open()?;
    let mut groups = v.review_voices("demo")?;
    let pending = groups.remove(0);
    assert!(pending.needs_review && pending.name.is_none());
    assert_eq!(groups[0].clips.len(), 1);
    v.correct_voice(
        "demo",
        Correction::Move {
            source: select(&pending),
            target: select(&groups[0]),
            clip: pending.clips[0].id.clone(),
        },
    )?;
    assert_eq!(v.voice_groups("demo")?.confirmed[0].len(), 2);
    assert!(v.voice_groups("demo")?.needs_review.is_empty());
    Ok(())
}

#[test]
fn privacy_inventory_scopes_devices_and_requires_current_withdrawal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut v = fixture(dir.path())?;
    let grant = v.record_consent(&event("p", Decision::Allow))?;
    let inventory = v.privacy_inventory("demo")?;
    assert_eq!(inventory["grants"][0]["id"], grant);
    assert_eq!(inventory["recordings"][0], "rec");
    assert_eq!(
        v.privacy_inventory("private")?["devices"],
        serde_json::json!([])
    );
    assert!(v.revoke_in_library("private", "d").is_err());
    assert!(
        v.record_consent(&Consent {
            previous: Some("stale".into()),
            ..event("p", Decision::Withdraw)
        })
        .is_err()
    );
    v.record_consent(&Consent {
        previous: Some(grant),
        ..event("p", Decision::Withdraw)
    })?;
    v.revoke_in_library("demo", "d")?;
    let after = v.privacy_inventory("demo")?;
    assert_eq!(after["devices"], serde_json::json!([]));
    assert_eq!(after["grants"], serde_json::json!([]));
    Ok(())
}

#[test]
fn privacy_regression_across_live_and_restored_interfaces() -> Result<()> {
    use crate::capture::recovery::restore;
    use integrations::{Issue, Scope};
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let key = root.join("key");
    let (mut v, req) = voice_fixture(root)?;
    let device = root.join("lost-device");
    v.pair("lost", "demo", 1024, &device)?;
    let lost = fs::read_to_string(device)?;
    let grant = v.authorize(&lost)?;
    v.revoke_in_library("demo", "lost")?;
    assert!(!v.active(&grant));
    assert!(v.authorize(&lost).is_err());
    let profile = v.extract_voice(&req, |_, _, _| Ok(unit_vector()))?.id;
    v.confirm_voice(
        "demo",
        people::review::Confirmation {
            profiles: vec![profile.clone()],
            name: "Synthetic".into(),
        },
    )?;
    let photo = test_image(&mut v)?;
    v.process_image("demo", |_| {
        Ok("level\tpage_num\tx\n5\t1\t1\t1\t1\t1\t0\t0\t2\t1\t90\t서울".into())
    })?;
    let job_id = v.enqueue(&job())?;
    let (_, lease) = claim(&mut v, &root.join("lease"))?;
    assert!(v.input(&job_id, &lost).is_err());
    assert!(v.input(&req.job, &lease).is_err());
    v.complete(&job_id, &lease, &output())?;
    let mut login = |library: &str| -> Result<String> {
        let path = root.join(library);
        v.add_reader(library, library, &path)?;
        v.login(library, &fs::read_to_string(path)?)
    };
    let reader = login("demo")?;
    let other = login("elsewhere")?;
    v.with_reader(&other, |r| {
        assert_eq!(r.page(None, 1)?["items"], serde_json::json!([]));
        assert!(r.summary("rec").is_err());
        assert!(r.segment("rec", &job_id).is_err());
        assert!(r.image(&photo).is_err());
        assert!(r.visuals(None, Some("서울"))?.is_empty());
        assert!(r.active_source("rec", &job_id).is_err());
        Ok(())
    })?;
    let vector = || {
        let mut data = vec![0.; 384];
        data[0] = 1.;
        data
    };
    assert!(
        v.retrieve(&other, "hello", |texts| {
            assert_eq!(texts.len(), 1);
            Ok(vec![vector()])
        })?
        .is_empty()
    );
    assert_eq!(
        v.retrieve(&reader, "hello", |_| Ok(vec![vector(), vector()]))?
            .len(),
        1
    );
    assert_eq!(
        v.with_reader(&reader, |r| r.summary("rec"))?.claims.len(),
        1
    );
    let delegated = v.issue_integration(
        &reader,
        Issue {
            library: "demo".into(),
            scopes: vec![Scope::Source],
            ttl: 300,
        },
    )?;
    let token = delegated["token"].as_str().unwrap();
    assert_eq!(
        v.integration(token, Scope::Source, |r| r.active_source("rec", &job_id))?["text"],
        "hello"
    );
    let late_job = v.enqueue(&Job {
        model: "late@2".into(),
        ..job()
    })?;
    let (_, late) = claim(&mut v, &root.join("late"))?;
    let backup = root.join("before");
    snapshot(&root.join("capture.db"), &backup, &key, false)?;
    v.record_consent(&event("p", Decision::Withdraw))?;
    assert!(v.review_audio("demo", &profile).is_err());
    assert_eq!(
        v.listening("demo", "rec")?["voice_names"],
        serde_json::json!([])
    );
    // Withdrawal affects the voice profile. Full recording deletion also
    // invalidates independently retained text, images and related derivatives.
    let preview = v.preview("demo", "rec")?;
    assert_eq!(preview.images, 1);
    assert_eq!(preview.index_entries, 2);
    v.delete("demo", "rec", &preview.confirmation)?;
    let plan = root.join("policy");
    v.recovery_policy(&plan, &key)?;
    let dest = root.join("recovered");
    restore(&backup, &dest, &key, &plan)?;
    let mut copy = Vault::open(&dest, &key)?;
    assert!(copy.authorize(&lost).is_err());
    assert!(copy.with_reader(&reader, |r| r.page(None, 1)).is_err());
    v.remove_reader("demo")?;
    for db in [&mut v, &mut copy] {
        assert!(db.with_reader(&reader, |r| r.page(None, 1)).is_err());
        assert!(
            db.integration(token, Scope::Source, |r| r.active_source("rec", &job_id))
                .is_err()
        );
        assert!(db.input(&late_job, &late).is_err());
        assert!(db.complete(&late_job, &late, &output()).is_err());
        assert!(db.listening("demo", "rec").is_err());
        for table in [
            "sessions",
            "chunks",
            "jobs",
            "artifacts",
            "result_index",
            "text_vectors",
            "summary_spans",
            "voice_profiles",
            "voice_matches",
            "voice_edits",
            "visuals",
            "image_text",
            "integrations",
        ] {
            let n: usize =
                db.0.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
            assert_eq!(n, 0, "remaining rows in {table}")
        }
    }
    Ok(())
}
