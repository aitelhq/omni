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

#[derive(serde::Serialize)]
pub struct Region {
    pub text: String,
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

fn regions(tsv: &str, w: u32, h: u32) -> Result<Vec<Region>> {
    if !tsv.starts_with("level\tpage_num\t") || tsv.len() > 4_194_304 {
        return Err("invalid OCR result".into());
    }
    let mut result = vec![];
    for line in tsv.lines().skip(1) {
        let fields: Vec<_> = line.splitn(12, '\t').collect();
        if fields.len() != 12 {
            return Err("invalid OCR row".into());
        }
        if fields[0] != "5" || fields[11].trim().is_empty() {
            continue;
        }
        let r = Region {
            text: fields[11].to_owned(),
            left: fields[6].parse()?,
            top: fields[7].parse()?,
            width: fields[8].parse()?,
            height: fields[9].parse()?,
        };
        if r.width == 0
            || r.height == 0
            || r.left.saturating_add(r.width) > w
            || r.top.saturating_add(r.height) > h
            || r.text.chars().any(char::is_control)
        {
            return Err("invalid OCR region".into());
        }
        result.push(r)
    }
    Ok(result)
}

impl Vault {
    pub fn process_image(
        &mut self,
        library: &str,
        worker: impl FnOnce(&[u8]) -> Result<String>,
    ) -> Result<Option<serde_json::Value>> {
        use rusqlite::OptionalExtension;
        let next=self.0.query_row("SELECT v.id,v.frame,v.descriptor,v.png FROM visible_images v LEFT JOIN image_text t ON t.image=v.id WHERE v.library=? AND t.image IS NULL ORDER BY v.frame,v.id LIMIT 1",[library],
    |r|Ok((r.get::<_,String>(0)?,r.get::<_,u64>(1)?,r.get::<_,String>(2)?,r.get::<_,Vec<u8>>(3)?))).optional()?;
        let Some((id, frame, raw, png)) = next else {
            return Ok(None);
        };
        let descriptor: Visual = serde_json::from_str(&raw)?;
        if descriptor.object_sha256 != hex::encode(digest(&SHA256, &png)) {
            return Err("corrupt frame".into());
        }
        let output = regions(&worker(&png)?, descriptor.width, descriptor.height)?;
        let n=self.0.execute("INSERT OR IGNORE INTO image_text SELECT id,? FROM visible_images WHERE id=? AND library=?",params![serde_json::to_string(&output)?,id,library])?;
        if n != 1 {
            return Err("visual no longer pending".into());
        }
        Ok(Some(
            serde_json::json!({"image":id,"frame":frame,"captured_us":descriptor.captured_us,"regions":output}),
        ))
    }
}

impl super::timeline::Reader<'_> {
    pub fn image(&self, id: &str) -> Result<Vec<u8>> {
        Ok(self.db.query_row(
            "SELECT png FROM visible_images WHERE id=? AND library=?",
            params![id, self.library],
            |r| r.get(0),
        )?)
    }
    pub fn visuals(
        &self,
        recording: Option<&str>,
        query: Option<&str>,
    ) -> Result<Vec<serde_json::Value>> {
        let mut stmt = self.db.prepare(
            "SELECT v.id,v.recording,v.frame,v.descriptor,
         (SELECT group_concat(json_extract(value,'$.text'),' ') FROM json_each(t.regions))
         FROM visible_images v LEFT JOIN image_text t ON v.id=t.image
         WHERE v.library=?1 AND (?2 IS NULL OR v.recording=?2) ORDER BY v.recording,v.frame,v.id",
        )?;
        let mut rows = stmt.query(params![self.library, recording])?;
        let mut result = vec![];
        let normalize = |s: &str| s.split_whitespace().collect::<String>().to_lowercase();
        let needle = query.map(normalize);
        while let Some(row) = rows.next()? {
            let text = row.get::<_, Option<String>>(4)?.unwrap_or_default();
            if needle
                .as_ref()
                .is_some_and(|n| n.is_empty() || !normalize(&text).contains(n))
            {
                continue;
            }
            let d: Visual = serde_json::from_str(row.get_ref(3)?.as_str()?)?;
            result.push(serde_json::json!({"image":row.get_ref(0)?.as_str()?,"recording":row.get_ref(1)?.as_str()?,"start":row.get::<_,u64>(2)?,"text":text,"source":d.source,"captured_us":d.captured_us}));
            if needle.is_some() && result.len() == 100 {
                break;
            }
        }
        Ok(result)
    }
}
