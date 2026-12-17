//! Operator-provided capabilities are data only. Never execute a worker,
//! resolve an endpoint or send credentials while selecting an adapter.
use super::{Job, Operation, Result};
use omni_protocol::session::Offer;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Live,
    Backfill,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Adapter {
    version: u16,
    id: String,
    operation: Operation,
    model: String,
    input: String,
    output: String,
    languages: Vec<String>,
    hardware: String,
    modes: Vec<Mode>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub job_id: String,
    pub library: String,
    mode: Mode,
    languages: Vec<String>,
    hardware: Vec<String>,
    adapters: Vec<Adapter>,
}

#[derive(Serialize)]
pub struct Selection {
    version: u16,
    pub adapter: String,
    mode: Mode,
    languages: Vec<String>,
    output: String,
    hardware: String,
}

fn identifier(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

impl Request {
    pub(super) fn select(&self, job: &Job, format: &Offer) -> Result<Selection> {
        let mut ids = HashSet::new();
        if self.adapters.len() > 128
            || self.languages.len() > 32
            || self
                .languages
                .iter()
                .chain(&self.hardware)
                .any(|s| !identifier(s))
            || self
                .adapters
                .iter()
                .any(|a| !identifier(&a.id) || !ids.insert(&a.id))
        {
            return Err("invalid capability manifest".into());
        }
        let output = match job.operation {
            Operation::Transcribe => "transcript.v1",
            Operation::Diarize => "speaker.v1",
            Operation::Checksum => "checksum.v1",
        };
        let input = format!("audio/pcm;{}", format.encoding);
        let compatible = |a: &&Adapter| {
            a.version == 1
                && a.operation == job.operation
                && a.model == job.model
                && a.input == input
                && a.output == output
                && a.modes.contains(&self.mode)
                && self.hardware.contains(&a.hardware)
                && self
                    .languages
                    .iter()
                    .all(|language| a.languages.contains(language))
        };
        let selected = self.adapters.iter().find(compatible).ok_or(
            "unsupported capability for requested mode, model, input, output, languages or hardware",
        )?;
        Ok(Selection {
            version: 1,
            adapter: selected.id.clone(),
            mode: self.mode,
            languages: self.languages.clone(),
            output: selected.output.clone(),
            hardware: selected.hardware.clone(),
        })
    }
}
