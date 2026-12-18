//! Optional TLS ingest and local process lifecycle. Administrative control stays on the filesystem.
#![forbid(unsafe_code)]
mod ingest;
pub mod review;
mod semantic;
pub mod timeline;
use axum::{Router, routing::get};
use omni_storage::capture::Vault;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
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
    #[serde(default)]
    allow_remote: bool,
    tls: Option<Tls>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tls {
    certificate: PathBuf,
    private_key: PathBuf,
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
    if !config.listen.ip().is_loopback() && (!config.allow_remote || config.tls.is_none()) {
        return Err(
            "Remote listening requires TLS and explicit opt-in. Use loopback for local health checks."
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

fn external(home: &Path, path: &Path) -> Result<PathBuf> {
    let target = if path.exists() {
        path.canonicalize()?
    } else {
        let absolute = std::path::absolute(path)?;
        absolute
            .parent()
            .ok_or("invalid secret path")?
            .canonicalize()?
            .join(absolute.file_name().ok_or("missing filename")?)
    };
    if target.starts_with(home.canonicalize()?) {
        return Err("keep secrets outside the profile".into());
    }
    Ok(target)
}

fn key(home: &Path) -> Result<PathBuf> {
    let file = std::env::var_os("OMNI_KEY_FILE").ok_or("set OMNI_KEY_FILE outside the profile")?;
    external(home, Path::new(&file))
}

pub fn keygen(home: &Path, out: &Path) -> Result<()> {
    directory(home)?;
    omni_storage::capture::new_key(&external(home, out)?)
}

#[cfg(feature = "postgres")]
fn managed(home: &Path) -> Result<omni_storage::capture::managed::Managed> {
    Ok(serde_json::from_slice(&fs::read(
        home.join("managed.json"),
    )?)?)
}
#[cfg(feature = "postgres")]
pub fn import_managed(home: &Path) -> Result<()> {
    let _lock = acquire(home)?.ok_or("stop server before migration")?;
    let backend = managed(home)?;
    let key = key(home)?;
    let source = home.join("data/capture.db");
    std::thread::spawn(move || backend.import(&source, &key))
        .join()
        .map_err(|_| "managed import failed")?
}
pub fn with_vault<T: Send>(
    home: &Path,
    work: impl FnOnce(&mut Vault) -> Result<T> + Send,
) -> Result<T> {
    if home.join("managed.json").try_exists()? {
        #[cfg(feature = "postgres")]
        {
            let backend = managed(home)?;
            let key = key(home)?;
            return std::thread::scope(|scope| {
                scope
                    .spawn(move || backend.run(&key, work))
                    .join()
                    .map_err(|_| "managed operation failed")?
            });
        }
        #[cfg(not(feature = "postgres"))]
        return Err("build with the postgres feature".into());
    }
    work(&mut vault(home)?)
}

fn vault(home: &Path) -> Result<Vault> {
    Vault::open(&home.join("data/capture.db"), &key(home)?)
}

pub fn dispatch_selected(
    home: &Path,
    request: &omni_storage::capture::jobs::dispatch::Request,
    ttl: u32,
    file: &Path,
) -> Result<omni_storage::capture::jobs::dispatch::Selection> {
    with_vault(home, |v| v.dispatch(request, ttl, &external(home, file)?))
}

pub fn dispatch(
    home: &Path,
    library: &str,
    op: omni_storage::capture::jobs::Operation,
    ttl: u32,
    file: &Path,
) -> Result<String> {
    with_vault(home, |v| v.lease(library, op, ttl, &external(home, file)?))
}

pub fn pair(home: &Path, device: &str, library: &str, quota: u64, out: &Path) -> Result<()> {
    configure(home)?;
    with_vault(home, |v| {
        v.pair(device, library, quota, &external(home, out)?)
    })
}

pub fn revoke(home: &Path, device: &str) -> Result<()> {
    with_vault(home, |v| v.revoke(device))
}

pub fn recovery_policy(home: &Path, out: &Path) -> Result<()> {
    let secret = key(home)?;
    with_vault(home, |v| v.recovery_policy(out, &secret))
}

pub fn snapshot(home: &Path, archive: &Path, policy: Option<&Path>) -> Result<()> {
    directory(home)?;
    let _lock = acquire(home)?.ok_or("stop the server before backup or restore")?;
    directory(&home.join("data"))?;
    let db = home.join("data/capture.db");
    if home.join("managed.json").try_exists()? {
        if policy.is_some() {
            return Err("restore into a fresh standalone profile first".into());
        }
        #[cfg(feature = "postgres")]
        {
            let backend = managed(home)?;
            let key = key(home)?;
            return std::thread::scope(|scope| {
                scope
                    .spawn(move || backend.export(&key, archive))
                    .join()
                    .map_err(|_| "managed export failed")?
            });
        }
        #[cfg(not(feature = "postgres"))]
        return Err("build with the postgres feature".into());
    }
    match policy {
        Some(plan) => omni_storage::capture::recovery::restore(archive, &db, &key(home)?, plan),
        None => omni_storage::capture::snapshot(&db, archive, &key(home)?, false),
    }
}

pub async fn serve(home: &Path) -> Result<()> {
    directory(home)?;
    let _lock = acquire(home)?.ok_or("An Omni server already owns this data directory")?;
    let stop = home.join("stop");
    if stop.try_exists()? {
        fs::remove_file(&stop)?;
    }
    let config = configure(home)?;
    let secure = if let Some(tls) = config.tls {
        let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(
            tls.certificate,
            external(home, &tls.private_key)?,
        )
        .await?;
        Some((tls, ingest::router(home)?))
    } else {
        None
    };
    let listener = TcpListener::bind(config.listen).await?;
    let address = listener.local_addr()?;
    fs::write(home.join("address"), address.to_string())?;
    let scheme = if secure.is_some() { "https" } else { "http" };
    println!("Listening on {scheme}://{address}");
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
    if let Some((tls, upload)) = secure {
        let handle = axum_server::Handle::new();
        let signal = handle.clone();
        tokio::spawn(async move {
            shutdown.await;
            signal.graceful_shutdown(Some(Duration::from_secs(2)));
        });
        axum_server::from_tcp_rustls(listener.into_std()?, tls)?
            .handle(handle)
            .serve(app.merge(upload).into_make_service())
            .await?;
    } else {
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown)
            .await?;
    }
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
        for invalid in [
            r#"{"listen":"0.0.0.0:443","allow_remote":true}"#,
            r#"{"listen":"0.0.0.0:443","tls":{"certificate":"cert","private_key":"key"}}"#,
        ] {
            fs::write(&config, invalid)?;
            assert!(init(dir.path()).is_err());
        }
        assert!(keygen(dir.path(), &dir.path().join("inside")).is_err());
        fs::write(&config, r#"{"listen":"[::1]:1234"}"#)?;
        assert_eq!(configure(dir.path())?.listen.port(), 1234);
        Ok(())
    }
}
