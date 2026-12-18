//! Exercise real encrypted queue, ingest and restart paths without a microphone.
use omni_protocol::session::Offer;
use omni_storage::{
    capture::{Hello, Result, Vault, new_key},
    spool::Spool,
};
use std::{
    fs,
    time::{Duration, Instant},
};

#[test]
#[ignore = "writes 1.38 GB of temporary audio; enable OMNI_PACED_DAY for real-time operation"]
fn synthetic_day() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let key = root.join("key");
    new_key(&key)?;
    let db = root.join("vault");
    let mut vault = Vault::open(&db, &key)?;
    let secret = root.join("device");
    vault.pair("client", "test", 2_000_000_000, &secret)?;
    let token = fs::read_to_string(secret)?;
    let hello = |resume| Hello {
        format: Offer {
            version: 1,
            encoding: "s16le".into(),
            sample_rate_hz: 8000,
            channels: 1,
            max_payload_bytes: 1_048_576,
        },
        conversion: "synthetic".into(),
        resume,
    };
    let (mut upload, mut ack) = vault.start(vault.authorize(&token)?, hello(None))?;
    let stream = ack.stream_id.clone();
    let rec = serde_json::to_value(upload.session())?["recording_id"]
        .as_str()
        .unwrap()
        .to_string();
    let open = || Spool::open(&root.join("pending"), &key, &stream, 4 * 481000);
    let mut spool = open()?;
    let paced = std::env::var("OMNI_PACED_DAY").as_deref() == Ok("1");
    let started = Instant::now();
    let mut commits = vec![];
    let mut retries = 0;
    let mut peak = 0;
    let mut pending = 0;
    const FRAMES: u64 = 240000;
    for seq in 0..2880u64 {
        if paced {
            std::thread::sleep(
                Duration::from_secs((seq + 1) * 30).saturating_sub(started.elapsed()),
            )
        }
        // Exercise the v1 wire contract even when the server also supports
        // optional timing anchors from newer capture clients.
        let h = serde_json::json!({
            "version":1,"recording_id":rec,"stream_id":stream,"sequence":seq,
            "media_type":"audio/pcm","encoding":"s16le","sample_rate_hz":8000,
            "channels":1,"start_sample":seq*FRAMES,"sample_count":FRAMES,
            "payload_bytes":FRAMES*2
        });
        let raw = serde_json::to_vec(&h)?;
        let mut wire = (raw.len() as u32).to_be_bytes().to_vec();
        wire.extend_from_slice(&raw);
        wire.resize(wire.len() + FRAMES as usize * 2, (seq % 251) as u8);
        spool.push(seq, &wire)?;
        pending += 1;
        peak = peak.max(pending);
        // Simulate a two-minute outage at the beginning of each hour.
        if seq % 120 < 3 {
            continue;
        }
        if seq % 120 == 3 {
            assert!(spool.push(seq + 1, &wire).is_err());
            drop(spool);
            drop(vault);
            spool = open()?;
            vault = Vault::open(&db, &key)?;
            (upload, ack) = vault.start(vault.authorize(&token)?, hello(Some(stream.clone())))?;
        }
        while let Some((n, packet)) = spool.replay(&ack)? {
            let t = Instant::now();
            if n % 120 == 0 {
                vault.commit(&upload, &packet)?;
                retries += 1
            }
            ack = vault.commit(&upload, &packet)?;
            commits.push(t.elapsed().as_micros());
            pending -= 1;
            assert_eq!(ack.contiguous, Some(n));
        }
    }
    let report = vault.preview("test", &rec)?;
    assert_eq!(report.chunks, 2880);
    assert_eq!(report.pcm_bytes, 2880 * FRAMES * 2);
    assert_eq!(pending, 0);
    assert_eq!(
        vault.listening("test", &rec)?["committed"],
        serde_json::json!([[0, 2880 * FRAMES]])
    );
    commits.sort_unstable();
    println!(
        "{}",
        serde_json::json!({"os":std::env::consts::OS,"arch":std::env::consts::ARCH,"paced":paced,"elapsed_seconds":started.elapsed().as_secs_f64(),"source_seconds":86400,"chunks":report.chunks,"peak_pending":peak,"lost_ack_retries":retries,"pending":pending,"missing_frames":0,"duplicate_ranges":0,"commit_p95_us":commits[commits.len()*95/100]})
    );
    Ok(())
}
