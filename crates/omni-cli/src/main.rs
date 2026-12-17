#![forbid(unsafe_code)]
use clap::{Parser, Subcommand};
use omni_server::Result;
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Manage a standalone Omni server")]
struct Cli {
    /// Data directory (defaults to ~/.omni)
    #[arg(long, env = "OMNI_HOME", global = true)]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create local configuration and migrate the database
    Init,
    /// Run the loopback server in the foreground
    Server,
    /// Print process status for this data directory
    Status,
    /// Request local shutdown and wait for the process lock
    Stop,
    /// Create a storage key in a new, external file
    Keygen { out: PathBuf },
    /// Issue one upload grant to a new device
    Pair {
        device: String,
        #[arg(long)]
        library: String,
        #[arg(long)]
        token_file: PathBuf,
        #[arg(long, default_value_t = 10_737_418_240)]
        quota_bytes: u64,
    },
    /// Terminate a device grant
    Revoke { device: String },
    /// Snapshot encrypted capture data while stopped
    Backup { archive: PathBuf },
    /// Restore to an empty profile with all grants disabled
    Restore { archive: PathBuf },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let home = cli
        .home
        .or_else(|| std::env::home_dir().map(|dir| dir.join(".omni")))
        .ok_or("Set --home to a writable directory")?;
    if home.as_os_str().is_empty() {
        return Err("Empty data directory".into());
    }
    match cli.command {
        Command::Keygen { out } => omni_server::keygen(&home, &out)?,
        Command::Pair {
            device,
            library,
            quota_bytes,
            token_file,
        } => omni_server::pair(&home, &device, &library, quota_bytes, &token_file)?,
        Command::Revoke { device } => omni_server::revoke(&home, &device)?,
        Command::Backup { archive } => omni_server::snapshot(&home, &archive, false)?,
        Command::Restore { archive } => omni_server::snapshot(&home, &archive, true)?,
        Command::Init => {
            omni_server::init(&home)?;
            println!("Initialized {}", home.display())
        }
        Command::Server => omni_server::serve(&home).await?,
        Command::Status => match omni_server::status(&home)? {
            Some(addr) => println!("Running on {addr}"),
            None => println!("Stopped"),
        },
        Command::Stop => {
            omni_server::stop(&home).await?;
            println!("Stopped")
        }
    }
    Ok(())
}
