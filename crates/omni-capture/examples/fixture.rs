//! Send synthetic interleaved PCM without opening an input device.
use omni_capture::{Capture, Settings, Source};
use std::{fs, thread::sleep, time::Duration};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let client = Capture::new(Settings {
        endpoint: args[1].clone(),
        directory: args[2].clone(),
        token: fs::read_to_string(&args[3])?.trim().to_owned(),
        ca_pem: fs::read_to_string(&args[4])?,
        capacity: 1000000,
    })?;
    let interrupt = args.get(5).is_some_and(|s| s == "--interrupt");
    client.start(Source {
        device: "Synthetic".into(),
        rate: 24000,
        channels: 1,
        conversion: "f32 to s16le".into(),
    })?;
    for n in 0..12 {
        client.push(vec![n; 960])?;
        sleep(Duration::from_millis(20));
        if interrupt && (n == 2 || n == 7) {
            for _ in 0..500 {
                let s = client.status();
                if s.queued == 0
                    && s.acknowledged == 3
                    && ((n == 2 && s.pending_bytes == 0)
                        || (n == 7 && s.offline && s.pending_bytes == 4800))
                {
                    break;
                }
                sleep(Duration::from_millis(10));
            }
            let s = client.status();
            println!("{} {} {}", s.acknowledged, s.pending_bytes, s.offline);
            let mut line = String::new();
            if std::io::stdin().read_line(&mut line)? == 0 {
                return Err("controller closed".into());
            }
        }
    }
    client.stop();
    for _ in 0..100 {
        if client.status().pending_bytes == 0 && client.status().queued == 0 {
            break;
        }
        sleep(Duration::from_millis(20));
    }
    let state = client.status();
    println!(
        "acknowledged={} pending={} recording={}",
        state.acknowledged,
        state.pending_bytes,
        state.recording.unwrap_or_default()
    );
    client.shutdown();
    if state.pending_bytes > 0 || state.queued != 0 || state.failure.is_some() || state.lost_us != 0
    {
        return Err("pending frames".into());
    }
    Ok(())
}
