//! Recheck the exact consent generation and source after inference.
//! A failed worker never leaves a pending biometric record.
use super::{authorize, finish_profile, reserve};
use crate::capture::{
    Result, Vault,
    jobs::{Turn, format, metadata, read_range},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub const MODEL: &str = "titanet-large/mono-soxr16k-vad2-l2-f32le192.v1@d51abcf31717ef28162f26acb9d44dd4127c3d44c9b8624f699f3425daca8e77";
pub const DIMENSIONS: usize = 192;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddingRequest {
    pub library: String,
    pub participant: String,
    pub grant: String,
    pub job: String,
    pub turn: Turn,
}

#[derive(Serialize)]
pub struct EmbeddingReceipt {
    pub id: String,
    pub model: &'static str,
    pub reused: bool,
}

impl EmbeddingRequest {
    fn check(&self, c: &Connection) -> Result<String> {
        authorize(
            c,
            &self.library,
            &self.participant,
            &self.grant,
            &self.job,
            &self.turn,
        )
    }

    fn existing(&self, c: &Connection) -> Result<Option<EmbeddingReceipt>> {
        Ok(c.query_row(
            "SELECT id FROM voice_profiles WHERE grant_id=? AND job=? AND speaker=?
             AND first_sample=? AND end_sample=? AND model=? AND embedding IS NOT NULL",
            params![
                self.grant,
                self.job,
                self.turn.speaker,
                self.turn.start,
                self.turn.end,
                MODEL
            ],
            |row| {
                Ok(EmbeddingReceipt {
                    id: row.get(0)?,
                    model: MODEL,
                    reused: true,
                })
            },
        )
        .optional()?)
    }
}

pub(super) fn validate(bytes: &[u8]) -> Result<()> {
    if bytes.len() != DIMENSIONS * 4 {
        return Err("unexpected embedding dimensions".into());
    }
    let energy: f64 = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|v| f64::from(f32::from_le_bytes(*v)).powi(2))
        .sum();
    if !energy.is_finite() || (energy - 1.0).abs() > 0.0001 {
        return Err("invalid embedding normalization".into());
    }
    Ok(())
}

impl Vault {
    /// The local worker receives only the authorized interleaved PCM and format.
    pub fn extract_voice(
        &mut self,
        req: &EmbeddingRequest,
        worker: impl FnOnce(&[u8], u32, u16) -> Result<Vec<u8>>,
    ) -> Result<EmbeddingReceipt> {
        let tx = self.0.transaction()?;
        let stream = req.check(&tx)?;
        if let Some(receipt) = req.existing(&tx)? {
            return Ok(receipt);
        }
        let fmt = format(&tx, &stream)?;
        let rate = u64::from(fmt.sample_rate_hz);
        let mut range = metadata(&tx, &req.job)?.0;
        range.start = req.turn.start;
        range.end = req.turn.end;
        if !(3 * rate..=12 * rate).contains(&(range.end - range.start)) {
            return Err("voice span must be 3 to 12 seconds".into());
        }
        let pcm = Zeroizing::new(read_range(&tx, &stream, &range)?);
        tx.commit()?;

        // Do not hold the vault lock while the worker is running.
        let vector = Zeroizing::new(worker(&pcm, fmt.sample_rate_hz, fmt.channels)?);
        drop(pcm);
        validate(&vector)?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        req.check(&tx)?;
        if let Some(receipt) = req.existing(&tx)? {
            return Ok(receipt);
        }
        let id = reserve(&tx, &req.grant, &req.job, &req.turn, MODEL)?;
        finish_profile(&tx, &id, &vector)?;
        tx.commit()?;
        Ok(EmbeddingReceipt {
            id,
            model: MODEL,
            reused: false,
        })
    }
}
