//! Save only decoded, validated pixel data. Discard any embedded file metadata.
use super::{Result, Vault, format, random, source};
use omni_protocol::visual::{Clock, Source, Visual};
use ring::digest::{SHA256, digest};
use rusqlite::params;
use std::io::Cursor;

fn canonical(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info()?;
    let i = reader.info();
    if i.animation_control.is_some()
        || i.width > 8192
        || i.height > 8192
        || u64::from(i.width) * u64::from(i.height) > 16_777_216
        || i.bit_depth != png::BitDepth::Eight
        || !matches!(i.color_type, png::ColorType::Rgb | png::ColorType::Rgba)
    {
        return Err("unsupported image".into());
    }
    let mut buffer = vec![0; reader.output_buffer_size().ok_or("invalid PNG")?];
    let frame = reader.next_frame(&mut buffer)?;
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, frame.width, frame.height);
    enc.set_color(frame.color_type);
    enc.write_header()?
        .write_image_data(&buffer[..frame.buffer_size()])?;
    Ok((frame.width, frame.height, out))
}

impl Vault {
    pub fn attach_image(
        &mut self,
        library: &str,
        clock: Clock,
        captured_us: u64,
        kind: Source,
        bytes: &[u8],
    ) -> Result<String> {
        if bytes.len() > 8_388_608 {
            return Err("image too large".into());
        }
        let (width, height, png) = canonical(bytes)?;
        let tx = self.0.transaction()?;
        let stream = source(&tx, library, &clock.recording)?;
        let descriptor = Visual {
            version: 1,
            object_sha256: hex::encode(digest(&SHA256, &png)),
            media_type: "image/png".into(),
            width,
            height,
            payload_bytes: png.len() as u64,
            captured_us,
            source: kind,
            clock,
        };
        let frame = descriptor
            .frame(format(&tx, &stream)?.sample_rate_hz)
            .ok_or("invalid visual mapping")?;
        tx.query_row("SELECT 1 FROM chunks c JOIN lifetimes l ON c.stream=l.stream WHERE c.stream=?1 AND c.first_sample<=?2 AND c.end_sample>?2 AND l.audio_removed=0 AND (l.audio_until IS NULL OR l.audio_until>unixepoch()) AND (l.text_until IS NULL OR l.text_until>unixepoch())",params![stream,frame],|_|Ok(()))?;
        let id = random()?.to_string();
        tx.execute(
            "INSERT INTO visuals VALUES(?,?,?,?,?)",
            params![id, stream, frame, serde_json::to_string(&descriptor)?, png],
        )?;
        tx.commit()?;
        Ok(id)
    }
}
