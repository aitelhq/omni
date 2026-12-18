use super::Result;
use std::{
    io::Write,
    process::{Command, Stdio},
};

pub fn encode(texts: Vec<String>) -> Result<Vec<Vec<f32>>> {
    let python = std::env::var_os("OMNI_MEMORY_PYTHON").ok_or("memory runtime missing")?;
    let root = std::env::var_os("OMNI_MEMORY_MODEL").ok_or("memory pack missing")?;
    let mut child = Command::new(python)
        .args([
            "-IB",
            "-c",
            include_str!("../../../deploy/memory/worker.py"),
        ])
        .arg(root)
        .env_remove("OMNI_KEY_FILE")
        .env_remove("OMNI_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().ok_or("pipe")?;
    let sent = input.write_all(&serde_json::to_vec(&texts)?);
    drop(input);
    let output = child.wait_with_output()?;
    sent?;
    if !output.status.success() {
        return Err("embedding failed".into());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}
