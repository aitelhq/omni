use clap::{Parser, Subcommand};
use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use omni_capture::{Capture, Settings, Source};
use std::{
    fs,
    io::BufRead,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Show recording devices without opening a recording stream
    Inputs,
    /// Import an upload credential into the operating system credential store
    Pair {
        #[arg(long)]
        profile: String,
        #[arg(long)]
        token_file: PathBuf,
    },
    /// Start visible microphone recording. Type pause, resume or stop.
    Record {
        #[arg(long)]
        endpoint: String,
        #[arg(long)]
        ca: PathBuf,
        #[arg(long)]
        directory: PathBuf,
        #[arg(long, default_value = "default")]
        profile: String,
        /// Explicit protected file for headless or test environments
        #[arg(long)]
        token_file: Option<PathBuf>,
        #[arg(long)]
        device: Option<String>,
        #[arg(long)]
        seconds: Option<u64>,
        #[arg(long, default_value_t = 268435456)]
        capacity: u64,
    },
}

fn file_token(path: PathBuf) -> Result<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(&path)?.permissions().mode() & 0o077 != 0 {
            return Err("credential file must have private permissions".into());
        }
    }
    let t = fs::read_to_string(path)?.trim().to_owned();
    if t.len() != 64 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid token file".into());
    }
    Ok(t)
}

const INPUT_TIMEOUT: Duration = Duration::from_secs(3);

// The monitor can itself be suspended. Check before submitting a callback,
// even on platforms where Instant does not advance through system sleep.
fn input_stalled(last: (Instant, SystemTime), now: (Instant, SystemTime)) -> bool {
    now.0.duration_since(last.0) > INPUT_TIMEOUT
        || now
            .1
            .duration_since(last.1)
            .is_ok_and(|d| d > INPUT_TIMEOUT)
}

fn pcm16<T: SizedSample>(samples: &[T]) -> Vec<u8>
where
    i16: FromSample<T>,
{
    samples
        .iter()
        .flat_map(|x| i16::from_sample_(*x).to_le_bytes())
        .collect()
}

fn stream<T: SizedSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    client: Arc<Capture>,
    fail: Arc<AtomicBool>,
    frames: Arc<AtomicU64>,
    seconds: Option<u64>,
) -> Result<cpal::Stream>
where
    i16: FromSample<T>,
{
    let failed = fail.clone();
    let channels = u64::from(config.channels);
    let limit = seconds
        .unwrap_or(u64::MAX)
        .saturating_mul(config.sample_rate as u64);
    let mut previous = (Instant::now(), SystemTime::now());
    Ok(device.build_input_stream(
        config,
        move |samples: &[T], _| {
            let remaining = limit
                .saturating_sub(frames.load(SeqCst))
                .saturating_mul(channels);
            let samples = &samples[..samples.len().min(remaining as usize)];
            if fail.load(SeqCst) || samples.is_empty() {
                return;
            }
            let now = (Instant::now(), SystemTime::now());
            if input_stalled(previous, now) {
                fail.store(true, SeqCst);
                return;
            }
            previous = now;
            let pcm = pcm16(samples);
            if client.push(pcm).is_err() {
                fail.store(true, SeqCst)
            } else {
                frames.fetch_add(samples.len() as u64 / channels, SeqCst);
            }
        },
        move |e| {
            if !matches!(e.kind(), cpal::ErrorKind::RealtimeDenied) {
                failed.store(true, SeqCst)
            }
        },
        None,
    )?)
}

fn main() -> Result<()> {
    let action = Args::parse().command;
    let host = cpal::default_host();
    let Action::Record {
        endpoint,
        ca,
        directory,
        profile,
        token_file,
        device,
        seconds,
        capacity,
    } = action
    else {
        match action {
            Action::Inputs => {
                for d in host.input_devices()? {
                    println!("{}  {}", d.id()?, d.description()?.name())
                }
            }
            Action::Pair {
                profile,
                token_file,
            } => keyring::Entry::new("io.aitelecom.omni", &profile)?
                .set_password(&file_token(token_file)?)?,
            _ => unreachable!(),
        }
        return Ok(());
    };
    let token = match token_file {
        Some(f) => file_token(f)?,
        None => keyring::Entry::new("io.aitelecom.omni", &profile)?.get_password()?,
    };
    let client = Capture::new(Settings {
        endpoint,
        ca_pem: fs::read_to_string(ca)?,
        directory: directory.to_str().ok_or("non UTF-8 path")?.into(),
        token,
        capacity,
    })?;
    let chosen = match device {
        Some(id) => host.device_by_id(&id.parse()?).ok_or("device not found")?,
        None => host.default_input_device().ok_or("no default microphone")?,
    };
    let id = chosen.id()?;
    let name = chosen.description()?.name().to_owned();
    let (tx, rx) = mpsc::channel();
    let cancel = tx.clone();
    ctrlc::set_handler(move || {
        let _ = cancel.send(String::from("stop"));
    })?;
    thread::spawn(move || {
        for line in std::io::stdin()
            .lock()
            .lines()
            .map_while(std::result::Result::ok)
        {
            if tx.send(line).is_err() {
                return;
            }
        }
        if seconds.is_none() {
            let _ = tx.send("stop".into());
        }
    });
    let mut running = true;
    let mut paused = false;
    let mut interrupted = false;
    let mut total = 0;
    while running {
        let d = host.device_by_id(&id).ok_or("input lost")?;
        let config = d.default_input_config()?;
        let f = config.sample_format();
        let source = Source {
            device: name.clone(),
            rate: config.sample_rate(),
            channels: config.channels(),
            conversion: if f == SampleFormat::I16 {
                "none".into()
            } else {
                format!("{f} to s16le")
            },
        };
        let fail = Arc::new(AtomicBool::new(false));
        let frames = Arc::new(AtomicU64::new(0));
        eprintln!(
            "Input: {name} | {} Hz | {} channels | {f} -> s16le",
            source.rate, source.channels
        );
        if paused {
            client.resume(source)?
        } else {
            client.start(source)?
        }
        macro_rules! open {
            ($t:ty) => {
                stream::<$t>(
                    &d,
                    config.into(),
                    client.clone(),
                    fail.clone(),
                    frames.clone(),
                    seconds,
                )?
            };
        }
        let audio = match f {
            SampleFormat::I16 => open!(i16),
            SampleFormat::I32 => open!(i32),
            SampleFormat::F32 => open!(f32),
            SampleFormat::I8 => open!(i8),
            SampleFormat::U16 => open!(u16),
            SampleFormat::U8 => open!(u8),
            SampleFormat::F64 => open!(f64),
            SampleFormat::I24 => open!(cpal::I24),
            _ => return Err("unsupported native format".into()),
        };
        eprintln!("● RECORDING | pause / resume / stop");
        audio.play()?;
        let begin = Instant::now();
        let mut report = begin;
        let mut last = 0;
        let mut progress = begin;
        loop {
            let count = frames.load(SeqCst);
            if count != last {
                progress = Instant::now();
                last = count;
            }
            let s = client.status();
            if fail.load(SeqCst) || s.failure.is_some() || progress.elapsed() > INPUT_TIMEOUT {
                eprintln!("Interrupted. Restart explicitly after checking device and queue.");
                interrupted = true;
                running = false;
                break;
            }
            if seconds.is_some_and(|n| begin.elapsed() >= Duration::from_secs(n)) {
                running = false;
                break;
            }
            if report.elapsed() >= Duration::from_secs(1) {
                eprintln!(
                    "● RECORDING | frames={count} pending={} offline={}",
                    s.pending_bytes, s.offline
                );
                report = Instant::now()
            }
            if let Ok(cmd) = rx.recv_timeout(Duration::from_millis(10)) {
                match cmd.trim() {
                    "pause" => break,
                    "stop" => {
                        running = false;
                        break;
                    }
                    _ => (),
                }
            }
        }
        // Invalidate the callback before closing the device. A PulseAudio
        // disconnect can leave ALSA blocked inside the CPAL worker join.
        fail.store(true, SeqCst);
        client.pause();
        #[cfg(target_os = "linux")]
        {
            let (done, closed) = mpsc::channel();
            thread::spawn(move || {
                drop(audio);
                let _ = done.send(());
            });
            if closed.recv_timeout(Duration::from_secs(2)).is_err() {
                eprintln!("Audio driver did not close. Exiting without reopening the input.");
                running = false;
                interrupted = true;
            }
        }
        #[cfg(not(target_os = "linux"))]
        drop(audio);
        total += frames.load(SeqCst);
        if running {
            paused = true;
            eprintln!("PAUSED | resume / stop");
            loop {
                match rx.recv().as_deref() {
                    Ok("resume") => break,
                    Ok("stop") | Err(_) => {
                        running = false;
                        break;
                    }
                    _ => (),
                }
            }
        }
    }
    eprintln!("STOPPED | frames={total}");
    client.stop();
    for _ in 0..100 {
        let s = client.status();
        if s.queued == 0 && s.pending_bytes == 0 {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    client.shutdown();
    let s = client.status();
    println!(
        "acknowledged={} pending={} lost_us={} recording={}",
        s.acknowledged,
        s.pending_bytes,
        s.lost_us,
        s.recording.as_deref().unwrap_or("none")
    );
    if interrupted || total == 0 || s.failure.is_some() {
        return Err("capture interrupted or no samples".into());
    }
    Ok(())
}

#[test]
fn reject_late_input_even_if_the_watchdog_was_suspended() {
    let t = Instant::now();
    let w = SystemTime::now();
    let gap = Duration::from_millis(3400);
    assert!(!input_stalled(
        (t, w),
        (t + INPUT_TIMEOUT, w + INPUT_TIMEOUT)
    ));
    assert!(input_stalled((t, w), (t, w + gap)));
    assert!(input_stalled((t, w), (t + gap, w)));
    assert!(!input_stalled((t, w), (t, w - gap)));
}

#[test]
fn desktop_backends_preserve_interleaving_and_pcm_endianness() {
    // Two stereo frames. Left and right intentionally have opposite signs.
    let bytes = [0, 128, 0, 64, 0, 192, 0, 0];
    assert_eq!(pcm16(&[-1.0_f32, 0.5, -0.5, 0.0]), bytes);
    assert_eq!(pcm16(&[-1.0_f64, 0.5, -0.5, 0.0]), bytes);
    assert_eq!(pcm16(&[i16::MIN, 16384, -16384, 0]), bytes);
    assert_eq!(pcm16(&[0_u16, 49152, 16384, 32768]), bytes);
    assert_eq!(pcm16(&[i32::MIN, 1 << 30, -(1 << 30), 0]), bytes);
    assert_eq!(pcm16(&[i8::MIN, 64, -64, 0]), bytes);
    assert_eq!(pcm16(&[0_u8, 192, 64, 128]), bytes);
}
