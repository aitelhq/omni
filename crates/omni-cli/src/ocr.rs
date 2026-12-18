use omni_server::Result;
use std::{
    io::Write,
    process::{Command, Stdio},
};

pub fn recognize(image: &[u8]) -> Result<String> {
    let mut child = Command::new("docker")
        .args([
            "run",
            "--rm",
            "-i",
            "--pull=never",
            "--network=none",
            "--read-only",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--user=65532:65532",
            "--memory=512m",
            "--pids-limit=32",
            "--log-driver=none",
            "omni-ocr:local",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let sent = child
        .stdin
        .take()
        .ok_or("worker input unavailable")?
        .write_all(image);
    let result = child.wait_with_output()?;
    sent?;
    if !result.status.success() {
        return Err("OCR worker failed".into());
    }
    Ok(String::from_utf8(result.stdout)?)
}
