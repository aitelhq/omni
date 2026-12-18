#![forbid(unsafe_code)]
mod ocr;
mod voice;
use clap::{Parser, Subcommand};
use omni_server::Result;
use omni_storage::capture::jobs::{Operation, Retention};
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
    #[cfg(feature = "postgres")]
    ImportManaged,
    /// Process one pending image in an offline OCR container
    Ocr {
        #[arg(long)]
        library: String,
    },
    /// Rebuild the local text index from active, retained final revisions
    RebuildSearch,
    /// Issue a local timeline account secret to a new private file
    AddReader {
        id: String,
        #[arg(long)]
        library: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Remove a reader and all their sessions
    RemoveReader { id: String },
    /// Start the private timeline API on a random loopback port
    Timeline,
    /// Verify and archive committed PCM chunks as FLAC
    Archive {
        #[arg(long)]
        library: String,
        recording: String,
    },
    /// Queue a JSON source-range request and print its job ID
    Enqueue { manifest: PathBuf },
    /// Match an exact queued job to a local adapter manifest before leasing
    Dispatch {
        manifest: PathBuf,
        #[arg(long, default_value_t = 300)]
        ttl: u32,
        #[arg(long)]
        out: PathBuf,
    },
    /// Dispatch the oldest queued or expired job to a new private file
    Lease {
        #[arg(long)]
        library: String,
        #[arg(long, value_parser=["checksum","transcribe","diarize"])]
        operation: String,
        #[arg(long, default_value_t = 300)]
        ttl: u32,
        #[arg(long)]
        out: PathBuf,
    },
    /// Record participant consent from a private JSON file
    Consent { manifest: PathBuf },
    /// Extract one consented voice embedding with a trusted local Python runtime
    Embed {
        manifest: PathBuf,
        #[arg(long)]
        python: PathBuf,
        #[arg(long)]
        model: PathBuf,
    },
    /// Start a private, temporary loopback voice review session
    Review {
        /// Enable destructive privacy operations for this library
        #[arg(long)]
        manage: bool,
        #[arg(long)]
        library: String,
    },
    /// Suggest anonymous recurring voices from active, compatible profiles
    VoiceGroups {
        #[arg(long)]
        library: String,
    },
    /// Check the latest decision for an opaque participant ID
    ConsentStatus {
        #[arg(long)]
        library: String,
        participant: String,
    },
    /// Print a private recording snapshot for local reconciliation
    Listening {
        #[arg(long)]
        library: String,
        recording: String,
    },
    /// Preview deletion and obtain a confirmation tied to its impact
    Preview {
        #[arg(long)]
        library: String,
        recording: String,
    },
    /// Delete the current recording and all descendants
    Delete {
        #[arg(long)]
        library: String,
        recording: String,
        #[arg(long)]
        confirm: String,
    },
    /// Update retention deadlines (UTC Unix seconds). Omitted classes keep their settings
    Retention {
        #[arg(long)]
        library: String,
        recording: String,
        #[arg(long)]
        audio_until: Option<i64>,
        #[arg(long)]
        text_until: Option<i64>,
        #[arg(long)]
        profile_until: Option<i64>,
    },
    /// Enforce all due retention policies
    Sweep,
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
    Restore {
        archive: PathBuf,
        #[arg(long)]
        policy: PathBuf,
    },
    /// Export the latest encrypted deletion and retention decisions
    RecoveryPolicy { out: PathBuf },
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
        #[cfg(feature = "postgres")]
        Command::ImportManaged => omni_server::import_managed(&home)?,
        Command::Archive { library, recording } => println!(
            "Archived {} chunks",
            omni_server::with_vault(&home, |v| v.archive(&library, &recording))?
        ),
        Command::Enqueue { manifest } => {
            let job = serde_json::from_reader(std::fs::File::open(manifest)?)?;
            println!("{}", omni_server::with_vault(&home, |v| v.enqueue(&job))?);
        }
        Command::Dispatch { manifest, ttl, out } => {
            use std::io::Read;
            let mut data = Vec::new();
            std::fs::File::open(manifest)?
                .take(65537)
                .read_to_end(&mut data)?;
            if data.len() > 65536 {
                return Err("capability manifest exceeds 64 KiB".into());
            }
            let request =
                serde_json::from_slice(&data).map_err(|_| "invalid capability manifest")?;
            let selected = omni_server::dispatch_selected(&home, &request, ttl, &out)?;
            println!("{}", serde_json::to_string(&selected)?);
        }
        Command::Lease {
            library,
            operation,
            ttl,
            out,
        } => {
            let op: Operation = serde_json::from_value(serde_json::Value::String(operation))?;
            println!("{}", omni_server::dispatch(&home, &library, op, ttl, &out)?);
        }
        Command::Consent { manifest } => {
            use std::io::Read;
            let mut data = Vec::new();
            std::fs::File::open(manifest)?
                .take(4097)
                .read_to_end(&mut data)?;
            if data.len() > 4096 {
                return Err("consent manifest exceeds 4 KiB".into());
            }
            let event = serde_json::from_slice(&data).map_err(|_| "invalid consent manifest")?;
            println!(
                "{}",
                omni_server::with_vault(&home, |v| v.record_consent(&event))?
            );
        }
        Command::Embed {
            manifest,
            python,
            model,
        } => voice::embed(&home, &manifest, &python, &model)?,
        Command::AddReader { id, library, out } => {
            omni_server::with_vault(&home, |v| v.add_reader(&id, &library, &out))?
        }
        Command::RemoveReader { id } => omni_server::with_vault(&home, |v| v.remove_reader(&id))?,
        Command::RebuildSearch => println!(
            "{}",
            omni_server::with_vault(&home, |v| v.rebuild_search())?
        ),
        Command::Ocr { library } => println!(
            "{}",
            serde_json::to_string(
                &omni_server::with_vault(&home, |v| v.process_image(&library, ocr::recognize))?
            )?
        ),
        Command::Timeline => omni_server::timeline::serve(home).await?,
        Command::Review { library, manage } => {
            omni_server::review::serve(home, library, manage).await?
        }
        Command::VoiceGroups { library } => {
            println!(
                "{}",
                serde_json::to_string(
                    &omni_server::with_vault(&home, |v| v.voice_groups(&library))?
                )?
            );
        }
        Command::ConsentStatus {
            library,
            participant,
        } => {
            println!(
                "{}",
                omni_server::with_vault(&home, |v| v.consent_status(&library, &participant))?
            );
        }
        Command::Listening { library, recording } => {
            let snapshot = omni_server::with_vault(&home, |v| v.listening(&library, &recording))?;
            println!("{}", serde_json::to_string(&snapshot)?);
        }
        Command::Preview { library, recording } => {
            let impact = omni_server::with_vault(&home, |v| v.preview(&library, &recording))?;
            println!("{}", serde_json::to_string_pretty(&impact)?);
        }
        Command::Delete {
            library,
            recording,
            confirm,
        } => omni_server::with_vault(&home, |v| v.delete(&library, &recording, &confirm))?,
        Command::Retention {
            library,
            recording,
            audio_until,
            text_until,
            profile_until,
        } => {
            omni_server::with_vault(&home, |v| {
                v.set_retention(
                    &library,
                    &recording,
                    Retention {
                        audio_until,
                        text_until,
                        profile_until,
                    },
                )
            })?;
        }
        Command::Sweep => omni_server::with_vault(&home, |v| v.sweep())?,
        Command::Keygen { out } => omni_server::keygen(&home, &out)?,
        Command::Pair {
            device,
            library,
            quota_bytes,
            token_file,
        } => omni_server::pair(&home, &device, &library, quota_bytes, &token_file)?,
        Command::Revoke { device } => omni_server::revoke(&home, &device)?,
        Command::Backup { archive } => omni_server::snapshot(&home, &archive, None)?,
        Command::RecoveryPolicy { out } => omni_server::recovery_policy(&home, &out)?,
        Command::Restore { archive, policy } => {
            omni_server::snapshot(&home, &archive, Some(&policy))?
        }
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
