//! Trusted local executable. No vault paths, credentials or participant IDs on the wire.
use omni_server::Result;
use omni_storage::capture::jobs::people::{DIMENSIONS, EmbeddingRequest, MODEL};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub fn embed(home: &Path, manifest: &Path, python: &Path, model: &Path) -> Result<()> {
    let mut data = Vec::new();
    std::fs::File::open(manifest)?
        .take(4097)
        .read_to_end(&mut data)?;
    if data.len() > 4096 {
        return Err("embedding request exceeds 4 KiB".into());
    }
    let request: EmbeddingRequest =
        serde_json::from_slice(&data).map_err(|_| "invalid embedding request")?;
    let receipt = omni_server::with_vault(home, |v| {
        v.extract_voice(&request, |pcm, rate, channels| {
            let mut cmd = Command::new(std::path::absolute(python)?);
            cmd.env_clear();
            #[cfg(windows)]
            if let Some(system) = std::env::var_os("SystemRoot") {
                cmd.env("SystemRoot", system);
            }
            let mut child = cmd
                .args([
                    "-I",
                    "-B",
                    "-c",
                    include_str!("../../../deploy/voice/worker.py"),
                ])
                .arg(include_str!("../../../deploy/voice/requirements.txt"))
                .arg(model.canonicalize()?)
                .arg(MODEL.split_once('@').unwrap().1)
                .arg(rate.to_string())
                .arg(channels.to_string())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            // The fixed worker writes one 768-byte response after consuming stdin.
            let mut input = child.stdin.take().ok_or("missing voice pipe")?;
            let deadline = Instant::now() + Duration::from_secs(90);
            thread::scope(|scope| -> Result<()> {
                let writer = scope.spawn(move || input.write_all(pcm));
                loop {
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            if status.code() == Some(3) {
                                return Err("voice span rejected by quality checks".into());
                            }
                            if !status.success() {
                                return Err(
                                    "check the local voice runtime and model checksum".into()
                                );
                            }
                            writer.join().map_err(|_| "voice input failed")??;
                            return Ok(());
                        }
                        Ok(None) if Instant::now() < deadline => {
                            thread::sleep(Duration::from_millis(20))
                        }
                        _ => {
                            let _ = child.kill();
                            let _ = child.wait();
                            return Err("voice worker unavailable or timed out".into());
                        }
                    }
                }
            })?;
            let mut bytes = Vec::new();
            child
                .stdout
                .take()
                .ok_or("missing voice result")?
                .take((4 * DIMENSIONS + 1) as u64)
                .read_to_end(&mut bytes)?;
            Ok(bytes)
        })
    })?;
    println!("{}", serde_json::to_string(&receipt)?);
    Ok(())
}
