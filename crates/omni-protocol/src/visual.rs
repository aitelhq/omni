//! Separate descriptors for still images and sampled video frames.
//! Clock anchors are valid only inside one continuous recording interval.
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Photo,
    ScreenRegion,
    VideoFrame { presentation_us: u64 },
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Clock {
    pub recording: String,
    pub anchor_us: u64,
    pub anchor_frame: u64,
    pub until_us: u64,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Visual {
    pub version: u16,
    pub object_sha256: String,
    pub media_type: String,
    pub width: u32,
    pub height: u32,
    pub payload_bytes: u64,
    pub captured_us: u64,
    pub source: Source,
    pub clock: Clock,
}

impl Visual {
    pub fn validate(&self, received: u64) -> Result<(), &'static str> {
        if self.version != 1 || self.media_type != "image/png" {
            return Err("unsupported visual format");
        }
        if !(1..=8_388_608).contains(&received)
            || self.payload_bytes != received
            || self.width == 0
            || self.height == 0
            || self.width > 8192
            || self.height > 8192
            || u64::from(self.width) * u64::from(self.height) > 16_777_216
        {
            return Err("invalid visual dimensions or size");
        }
        if self.object_sha256.len() != 64
            || !self
                .object_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err("invalid visual reference");
        }
        if self.clock.recording.trim().is_empty()
            || self.clock.recording.len() > 128
            || !(self.clock.anchor_us..self.clock.until_us).contains(&self.captured_us)
        {
            return Err("outside clock interval");
        }
        Ok(())
    }
    pub fn frame(&self, rate: u32) -> Option<u64> {
        self.validate(self.payload_bytes).ok()?;
        if rate == 0 {
            return None;
        }
        let offset =
            u128::from(self.captured_us - self.clock.anchor_us) * u128::from(rate) / 1_000_000;
        self.clock.anchor_frame.checked_add(offset.try_into().ok()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example(source: Source) -> Visual {
        Visual {
            version: 1,
            object_sha256: "a".repeat(64),
            media_type: "image/png".into(),
            width: 800,
            height: 600,
            payload_bytes: 1234,
            captured_us: 1_500_000,
            source,
            clock: Clock {
                recording: "demo".into(),
                anchor_us: 1_000_000,
                anchor_frame: 8000,
                until_us: 2_000_000,
            },
        }
    }
    #[test]
    fn descriptors_without_pcm_and_half_open_clock() {
        for source in [
            Source::Photo,
            Source::ScreenRegion,
            Source::VideoFrame {
                presentation_us: 123456,
            },
        ] {
            let mut v = example(source);
            let encoded = serde_json::to_string(&v).unwrap();
            assert!(!encoded.contains("channels"));
            assert_eq!(serde_json::from_str::<Visual>(&encoded).unwrap(), v);
            assert_eq!(v.frame(16000), Some(16000));
            v.captured_us = v.clock.until_us;
            assert_eq!(v.frame(16000), None);
        }
    }
    #[test]
    fn reject_invalid_sizes_hash_formats_and_clock_overflow() {
        let mut v = example(Source::Photo);
        assert!(v.validate(1233).is_err());
        v.clock.anchor_frame = u64::MAX;
        assert_eq!(v.frame(16000), None);
        v.width = u32::MAX;
        assert!(v.validate(1234).is_err());
        v.width = 1;
        v.media_type = "audio/pcm".into();
        assert!(v.validate(1234).is_err());
        v.media_type = "image/png".into();
        v.object_sha256 = "file:///private".into();
        assert!(v.validate(1234).is_err());
    }
}
