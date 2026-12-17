//! Local-only process lifecycle. Administrative control stays on the filesystem.
#![forbid(unsafe_code)]
use axum::{Router, routing::get};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Write},
    net::SocketAddr,
    path::Path,
    time::Duration,
};
use tokio::net::TcpListener;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    listen: SocketAddr,
}

fn directory(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(path)
}

fn configure(home: &Path) -> Result<Config> {
    directory(home)?;
    let path = home.join("config.json");
    match File::create_new(&path) {
        Ok(mut file) => writeln!(file, "{{\"listen\":\"127.0.0.1:8787\"}}")?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    let config: Config = serde_json::from_reader(File::open(path)?)?;
    if !config.listen.ip().is_loopback() {
        return Err(
            "Remote listening requires TLS and explicit opt-in. This build supports loopback only."
                .into(),
        );
    }
    for dir in ["data", "media", "models", "logs", "backups"] {
        directory(&home.join(dir))?;
    }
    omni_storage::Store::open(home.join("data/omni.db"))?;
    Ok(config)
}

pub fn init(home: &Path) -> Result<()> {
    configure(home)?;
    Ok(())
}

fn acquire(home: &Path) -> Result<Option<File>> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(home.join("server.lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn status(home: &Path) -> Result<Option<String>> {
    if !home.try_exists()? || acquire(home)?.is_some() {
        return Ok(None);
    }
    Ok(Some(fs::read_to_string(home.join("address"))?))
}

pub async fn stop(home: &Path) -> Result<()> {
    if !home.try_exists()? || acquire(home)?.is_some() {
        return Ok(());
    }
    fs::write(home.join("stop"), b"")?;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if acquire(home)?.is_some() {
            return Ok(());
        }
    }
    Err("Server did not stop within five seconds".into())
}

pub async fn serve(home: &Path) -> Result<()> {
    directory(home)?;
    let _lock = acquire(home)?.ok_or("An Omni server already owns this data directory")?;
    let stop = home.join("stop");
    if stop.try_exists()? {
        fs::remove_file(&stop)?;
    }
    let config = configure(home)?;
    let listener = TcpListener::bind(config.listen).await?;
    let address = listener.local_addr()?;
    fs::write(home.join("address"), address.to_string())?;
    println!("Listening on http://{address}");
    let app = Router::new().route("/health", get(|| async { "ok\n" }));
    let shutdown = async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => (),
            _ = async {
                while matches!(stop.try_exists(),Ok(false)) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            } => (),
        }
    };
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await?;
    fs::remove_file(home.join("address"))?;
    if home.join("stop").try_exists()? {
        fs::remove_file(home.join("stop"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn init_preserves_config_and_rejects_remote() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let config = dir.path().join("config.json");
        for addr in ["0.0.0.0:8080", "[::]:8080", "192.168.0.1:443"] {
            fs::write(&config, format!("{{\"listen\":\"{addr}\"}}"))?;
            assert!(
                init(dir.path())
                    .unwrap_err()
                    .to_string()
                    .contains("loopback")
            );
        }
        fs::write(&config, r#"{"listen":"[::1]:1234"}"#)?;
        assert_eq!(configure(dir.path())?.listen.port(), 1234);
        Ok(())
    }
}
