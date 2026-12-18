//! Optional local evaluation. Only aggregate counts leave the evaluator.
use super::*;
use serde::Deserialize;
use std::{env, path::Path, process::Command};

#[derive(Deserialize)]
struct Sample {
    split: String,
    voice: String,
    language: String,
    session: u8,
    vector: Option<Vec<f32>>,
}

#[derive(Default, Serialize)]
struct Counts {
    different: usize,
    false_merges: usize,
    same: usize,
    false_splits: usize,
}

impl Counts {
    fn record(&mut self, same: bool, linked: bool) {
        if same {
            self.same += 1;
            self.false_splits += usize::from(!linked);
        } else {
            self.different += 1;
            self.false_merges += usize::from(linked);
        }
    }
}

fn evaluate(
    samples: &[Sample],
    split: &str,
    threshold: Option<f64>,
) -> Result<(f64, serde_json::Value)> {
    let mut profiles = Vec::new();
    let mut labels = Vec::new();
    let mut rejected = 0;
    for sample in samples.iter().filter(|s| s.split == split) {
        let Some(vector) = &sample.vector else {
            rejected += 1;
            continue;
        };
        let bytes: Vec<u8> = vector.iter().flat_map(|v| v.to_le_bytes()).collect();
        let id = format!("{}-{}", sample.voice, sample.session);
        profiles.push(Profile {
            id: id.clone(),
            stream: id.clone(),
            grant: id,
            speaker: 1,
            vector: normalize(&bytes)?,
        });
        labels.push(sample);
    }
    let threshold = threshold.unwrap_or_else(|| {
        let mut largest = 0.0f64;
        for (i, a) in profiles.iter().enumerate() {
            for (j, b) in profiles[..i].iter().enumerate() {
                if labels[i].voice != labels[j].voice {
                    largest = largest.max(a.cosine(b));
                }
            }
        }
        ((largest * 100.0).floor() + 1.0) / 100.0
    });
    let groups = group(&profiles, threshold, || Ok(()))?;
    let mut pairs = BTreeMap::<&str, Counts>::new();
    for (i, a) in profiles.iter().enumerate() {
        for (j, b) in profiles[..i].iter().enumerate() {
            let linked = groups
                .suggested
                .iter()
                .any(|g| g.profiles.contains(&a.id) && g.profiles.contains(&b.id));
            let same = labels[i].voice == labels[j].voice;
            let language = if labels[i].language == labels[j].language {
                &labels[i].language
            } else {
                "between_locales"
            };
            for key in ["all", language] {
                pairs.entry(key).or_default().record(same, linked);
            }
        }
    }
    Ok((
        threshold,
        serde_json::json!({"accepted":profiles.len(),"rejected":rejected,"groups":groups.suggested.len(),"unlinked":groups.unlinked.len(),"pairs":pairs}),
    ))
}

#[test]
#[ignore = "requires macOS voices and local TitaNet weights"]
fn multilingual_sessions() -> Result<()> {
    let output = Command::new(env::var("VOICE_PYTHON")?)
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args(["-B", "-m", "benchmarks.voice.fixtures"])
        .arg(env::var("VOICE_MODEL")?)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let samples: Vec<Sample> = serde_json::from_slice(&output.stdout)?;
    assert_eq!(samples.len(), 54);
    let mut identities = BTreeMap::new();
    for sample in &samples {
        assert_eq!(
            identities.entry(&sample.voice).or_insert(&sample.split),
            &&sample.split
        );
    }
    assert_eq!(identities.len(), 18);
    let (threshold, calibration) = evaluate(&samples, "calibration", None)?;
    assert_eq!(
        threshold, THRESHOLD,
        "calibration changed; review before testing"
    );
    let (_, held_out) = evaluate(&samples, "held_out", Some(threshold))?;
    println!(
        "{}",
        serde_json::json!({"model":MODEL,"threshold":threshold,"calibration":calibration,"held_out":held_out})
    );
    Ok(())
}
