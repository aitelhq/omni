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
        Command::Init => {
            omni_server::init(&home)?;
            println!("Initialized {}", home.display())
        }
        Command::Server => omni_server::serve(&home).await?,
        Command::Status => match omni_server::status(&home)? {
            Some(addr) => println!("Running on http://{addr}"),
            None => println!("Stopped"),
        },
        Command::Stop => {
            omni_server::stop(&home).await?;
            println!("Stopped")
        }
    }
    Ok(())
}
