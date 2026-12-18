//! Shared capture protocol types. Transport and authorization belong to the server.
#![forbid(unsafe_code)]

pub mod session;
pub mod visual;
use serde::{Deserialize, Serialize};

/// Client monotonic offset and server wall time estimate at the first sample.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Timing {
    pub elapsed_us: u64,
    pub server_ms: i64,
    pub uncertainty_ms: Option<u64>,
    pub gap_us: u64,
}

/// Header for one interleaved, signed 16-bit little-endian PCM chunk.
/// Sample offsets and counts are measured in frames per channel.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PcmHeader {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<Timing>,
    pub version: u16,
    pub recording_id: String,
    pub stream_id: String,
    pub sequence: u64,
    pub media_type: String,
    pub encoding: String,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub start_sample: u64,
    pub sample_count: u64,
    pub payload_bytes: u64,
}

impl PcmHeader {
    /// Check frame consistency. Callers must also enforce size limits before
    /// buffering, authorize the stream and verify its negotiated format.
    pub fn validate(&self, received_bytes: u64) -> Result<(), &'static str> {
        if self.version != 1 || self.media_type != "audio/pcm" || self.encoding != "s16le" {
            return Err("unsupported PCM protocol or format");
        }
        if self.recording_id.trim().is_empty() || self.stream_id.trim().is_empty() {
            return Err("missing recording or stream ID");
        }
        if self.channels == 0 || self.sample_rate_hz == 0 || self.sample_count == 0 {
            return Err("empty PCM format or range");
        }
        self.start_sample
            .checked_add(self.sample_count)
            .ok_or("sample range overflow")?;
        let expected = self
            .sample_count
            .checked_mul(u64::from(self.channels) * 2)
            .ok_or("payload size overflow")?;
        if self.payload_bytes != expected || received_bytes != expected {
            return Err("inconsistent PCM payload length");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> PcmHeader {
        let doc = include_str!("../../../docs/architecture.md");
        let (_, example) = doc.split_once("Example PCM chunk header").unwrap();
        let (_, json) = example.split_once("```json").unwrap();
        serde_json::from_str(json.split_once("```").unwrap().0).unwrap()
    }

    #[test]
    fn documented_frame_round_trips() {
        let frame = example();
        frame.validate(9600).unwrap();
        let json = serde_json::to_string(&frame).unwrap();
        assert_eq!(serde_json::from_str::<PcmHeader>(&json).unwrap(), frame);
    }

    #[test]
    fn checks_interleaved_length() {
        let mut frame = example();
        frame.channels = 2;
        assert!(frame.validate(9600).is_err());
        frame.payload_bytes = 19200;
        assert!(frame.validate(19199).is_err());
        frame.validate(19200).unwrap();
    }

    #[test]
    fn rejects_overflows() {
        let mut frame = example();
        frame.start_sample = u64::MAX;
        assert!(frame.validate(9600).is_err());
        frame.start_sample = 0;
        frame.sample_count = u64::MAX;
        assert_eq!(frame.validate(9600), Err("payload size overflow"));
    }

    #[test]
    fn rejects_unknown_versions_and_formats() {
        let mut frame = example();
        frame.version = 2;
        assert!(frame.validate(9600).is_err());
        frame.version = 1;
        frame.encoding = "f32le".into();
        assert!(frame.validate(9600).is_err());
    }
}
