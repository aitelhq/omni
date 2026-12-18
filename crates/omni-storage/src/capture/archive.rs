//! Each verified replacement is atomic. Other chunks remain readable on interruption.
use super::{Result, Vault, jobs};
use flacenc::{component::BitRepr, error::Verify};
use rusqlite::{OptionalExtension, params};

pub(super) fn decode(codec: &str, bytes: Vec<u8>) -> Result<Vec<u8>> {
    if codec == "pcm" {
        return Ok(bytes);
    }
    if codec != "flac" {
        return Err("invalid codec".into());
    }
    let mut reader = claxon::FlacReader::new(bytes.as_slice())?;
    let mut pcm = Vec::new();
    for sample in reader.samples() {
        pcm.extend_from_slice(&i16::try_from(sample?)?.to_le_bytes());
    }
    Ok(pcm)
}

fn encode(data: &[u8], channels: u16, rate: u32) -> Result<Vec<u8>> {
    if !(1..=8).contains(&channels) || rate > 384000 || data.len() < 32 * usize::from(channels) {
        return Err("unsupported FLAC format or short chunk, PCM retained".into());
    }
    let (frames, remainder) = data.as_chunks::<2>();
    if !remainder.is_empty() || !frames.len().is_multiple_of(usize::from(channels)) {
        return Err("unaligned PCM, source retained".into());
    }
    let samples: Vec<i32> = frames
        .iter()
        .map(|p| i32::from(i16::from_le_bytes(*p)))
        .collect();
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|_| "FLAC configuration")?;
    let source =
        flacenc::source::MemSource::from_samples(&samples, channels as usize, 16, rate as usize);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|_| "FLAC encode")?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream.write(&mut sink).map_err(|_| "FLAC write")?;
    let encoded = sink.as_slice().to_vec();
    if decode("flac", encoded.clone())? != data {
        return Err("FLAC verification failed".into());
    }
    Ok(encoded)
}

impl Vault {
    pub fn archive(&mut self, library: &str, recording: &str) -> Result<u64> {
        let stream = jobs::source(&self.0, library, recording)?;
        let format = jobs::format(&self.0, &stream)?;
        let mut count = 0;
        let limit: Option<u64> = self.0.query_row(
            "SELECT max(seq) FROM chunks WHERE stream=?",
            [&stream],
            |r| r.get(0),
        )?;
        let Some(limit) = limit else { return Ok(0) };
        let mut cursor = 0;
        while cursor <= limit {
            jobs::require_audio(&self.0, &stream)?;
            let row=self.0.query_row("SELECT seq,pcm FROM chunks WHERE stream=? AND seq BETWEEN ? AND ? AND codec='pcm' ORDER BY seq LIMIT 1",
                params![stream,cursor,limit],|r|Ok((r.get::<_,u64>(0)?,r.get::<_,Vec<u8>>(1)?))).optional()?;
            let Some((seq, pcm)) = row else { break };
            let compressed = encode(&pcm, format.channels, format.sample_rate_hz)?;
            let tx = self
                .0
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            jobs::require_audio(&tx, &stream)?;
            count+=tx.execute("UPDATE chunks SET original_bytes=length(pcm),pcm=?,codec='flac' WHERE stream=? AND seq=? AND codec='pcm' AND pcm=?",
                params![compressed,stream,seq,pcm])? as u64;
            tx.commit()?;
            cursor = seq + 1;
        }
        Ok(count)
    }
}

#[test]
fn interleaved_roundtrip() {
    for channels in [1, 2, 4, 8] {
        let samples: Vec<u8> = (0..4800 * i32::from(channels))
            .flat_map(|i| (i as i16).wrapping_mul(73).to_le_bytes())
            .collect();
        assert_eq!(
            decode("flac", encode(&samples, channels, 48000).unwrap()).unwrap(),
            samples
        );
    }
}
