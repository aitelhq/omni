//! One ordered live stream. Durable replay and deduplication belong to ingest.
use crate::PcmHeader;
use serde::{Deserialize, Serialize};
use std::io::{self, Read};

pub const MAX_HEADER: usize = 4096;
pub const MAX_PCM: u64 = 1_048_576;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub version: u16,
    pub encoding: String,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub max_payload_bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct Session {
    recording_id: String,
    stream_id: String,
    format: Offer,
    next_sequence: u64,
    next_sample: u64,
}

pub struct Frame {
    pub header: PcmHeader,
    pub pcm: Vec<u8>,
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn read_json<T: serde::de::DeserializeOwned>(input: &mut impl Read) -> io::Result<T> {
    let mut size = [0; 4];
    input.read_exact(&mut size)?;
    let len = u32::from_be_bytes(size) as usize;
    if !(1..=MAX_HEADER).contains(&len) {
        return Err(invalid("invalid header length"));
    }
    let mut buf = [0; MAX_HEADER];
    input.read_exact(&mut buf[..len])?;
    serde_json::from_slice(&buf[..len]).map_err(|_| invalid("invalid JSON header"))
}

impl Session {
    /// IDs must come from the server after authorization.
    pub fn accept(input: &mut impl Read, recording_id: &str, stream_id: &str) -> io::Result<Self> {
        let format: Offer = read_json(input)?;
        Self::negotiate(format, recording_id, stream_id)
    }

    pub fn negotiate(mut format: Offer, recording_id: &str, stream_id: &str) -> io::Result<Self> {
        if format.version != 1
            || format.encoding != "s16le"
            || !(1..=384000).contains(&format.sample_rate_hz)
            || !(1..=32).contains(&format.channels)
            || format.max_payload_bytes < u64::from(format.channels) * 2
            || recording_id.trim().is_empty()
            || stream_id.trim().is_empty()
        {
            return Err(invalid("unsupported stream offer"));
        }
        format.max_payload_bytes = format.max_payload_bytes.min(MAX_PCM);
        Ok(Self {
            recording_id: recording_id.into(),
            stream_id: stream_id.into(),
            format,
            next_sequence: 0,
            next_sample: 0,
        })
    }

    /// Decode one frame without advancing the live cursor. The persistent
    /// receiver owns gap tracking and sequence conflict detection.
    pub fn decode_replay(&self, input: &mut impl Read) -> io::Result<Frame> {
        let header: PcmHeader = read_json(input)?;
        header.validate(header.payload_bytes).map_err(invalid)?;
        if header.payload_bytes > self.format.max_payload_bytes {
            return Err(invalid("payload exceeds negotiated limit"));
        }
        if header.recording_id != self.recording_id
            || header.stream_id != self.stream_id
            || header.sample_rate_hz != self.format.sample_rate_hz
            || header.channels != self.format.channels
        {
            return Err(invalid("stream identity or format changed"));
        }
        let mut pcm = vec![0; header.payload_bytes as usize];
        input.read_exact(&mut pcm)?;
        Ok(Frame { header, pcm })
    }

    /// Discard the transport on any error. No cursor changes until the body is complete.
    pub fn decode(&mut self, input: &mut impl Read) -> io::Result<Frame> {
        let Frame { header, pcm } = self.decode_replay(input)?;
        if header.sequence != self.next_sequence || header.start_sample != self.next_sample {
            return Err(invalid("unexpected sequence or sample offset"));
        }
        self.next_sequence = header
            .sequence
            .checked_add(1)
            .ok_or_else(|| invalid("sequence overflow"))?;
        self.next_sample = header.start_sample + header.sample_count;
        Ok(Frame { header, pcm })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wire(value: &impl Serialize) -> Vec<u8> {
        let json = serde_json::to_vec(value).unwrap();
        let mut bytes = (json.len() as u32).to_be_bytes().to_vec();
        bytes.extend(json);
        bytes
    }
    fn session(version: u16) -> io::Result<Session> {
        let offer = json!({"version":version,"encoding":"s16le","sample_rate_hz":48000,"channels":1,"max_payload_bytes":8});
        Session::accept(&mut wire(&offer).as_slice(), "r", "s")
    }
    fn header() -> PcmHeader {
        PcmHeader {
            timing: None,
            version: 1,
            recording_id: "r".into(),
            stream_id: "s".into(),
            sequence: 0,
            media_type: "audio/pcm".into(),
            encoding: "s16le".into(),
            sample_rate_hz: 48000,
            channels: 1,
            start_sample: 0,
            sample_count: 2,
            payload_bytes: 4,
        }
    }

    #[test]
    fn rejects_limits_before_body_read() {
        assert!(session(2).is_err());
        let mut s = session(1).unwrap();
        let mut h = header();
        h.sample_count = 5;
        h.payload_bytes = 10;
        for bytes in [u32::MAX.to_be_bytes().to_vec(), wire(&h)] {
            assert_eq!(
                s.decode(&mut bytes.as_slice()).err().unwrap().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn rejects_truncation_and_conflicts() {
        let mut s = session(1).unwrap();
        let mut bytes = wire(&header());
        bytes.extend([0, 1, 2, 3]);
        for n in [2, 10, bytes.len() - 1] {
            assert_eq!(
                s.decode(&mut &bytes[..n]).err().unwrap().kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
        assert_eq!(s.decode(&mut bytes.as_slice()).unwrap().pcm, [0, 1, 2, 3]);
        assert!(s.decode(&mut bytes.as_slice()).is_err());
        let mut h = header();
        h.sequence = 1;
        h.start_sample = 2;
        for (rate, channels) in [(44100, 1), (48000, 2), (48000, 1)] {
            h.sample_rate_hz = rate;
            h.channels = channels;
            h.payload_bytes = 4 * u64::from(channels);
            let mut bytes = wire(&h);
            bytes.extend(vec![0; h.payload_bytes as usize]);
            assert_eq!(
                s.decode(&mut bytes.as_slice()).is_ok(),
                rate == 48000 && channels == 1
            );
        }
    }
}
