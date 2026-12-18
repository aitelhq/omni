//! On-demand suggestions. No permanent identity, graph or second vector index.
use super::{MODEL, Result, Vault, embeddings};
use rusqlite::{Connection, params};
use serde::Serialize;
use std::collections::BTreeMap;
use zeroize::Zeroizing;

const THRESHOLD: f64 = 0.92;

#[derive(Serialize)]
pub struct VoiceGroups {
    pub schema: &'static str,
    pub model: &'static str,
    pub threshold: f64,
    pub suggested: Vec<Suggestion>,
    pub unlinked: Vec<String>,
    pub confirmed: Vec<Vec<String>>,
    pub needs_review: Vec<String>,
}

#[derive(Serialize)]
pub struct Suggestion {
    pub profiles: Vec<String>,
    pub recordings: usize,
    pub minimum_cosine: f64,
}

struct Profile {
    id: String,
    stream: String,
    grant: String,
    speaker: u8,
    vector: Zeroizing<Vec<f64>>,
}

impl Profile {
    fn cosine(&self, other: &Self) -> f64 {
        self.vector
            .iter()
            .zip(other.vector.iter())
            .map(|(a, b)| a * b)
            .sum::<f64>()
            .clamp(-1.0, 1.0)
    }
}

fn normalize(bytes: &[u8]) -> Result<Zeroizing<Vec<f64>>> {
    embeddings::validate(bytes)?;
    let mut vector = Zeroizing::new(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|v| f64::from(f32::from_le_bytes(*v)))
            .collect::<Vec<_>>(),
    );
    let norm = vector.iter().map(|v| v * v).sum::<f64>().sqrt();
    for v in vector.iter_mut() {
        *v /= norm;
    }
    Ok(vector)
}

fn load(c: &Connection, library: &str) -> Result<Vec<Profile>> {
    let mut stmt = c.prepare(
        "SELECT p.id,p.stream,p.grant_id,p.speaker,v.embedding FROM attributed_voices p
         JOIN voice_profiles v ON v.id=p.id
         WHERE p.library=?1 AND p.model=?2 AND p.decision IS NULL AND NOT p.needs_review
         ORDER BY p.id",
    )?;
    let mut rows = stmt.query(params![library, MODEL])?;
    let mut profiles = Vec::new();
    while let Some(r) = rows.next()? {
        let bytes = r.get_ref(4)?.as_blob()?;
        profiles.push(Profile {
            id: r.get(0)?,
            stream: r.get(1)?,
            grant: r.get(2)?,
            speaker: r.get(3)?,
            vector: normalize(bytes)?,
        });
    }
    Ok(profiles)
}

// Recheck immutable profile IDs without holding a read lock across comparisons.
// Membership changes invalidate this pass.
fn still_eligible(c: &Connection, library: &str, profiles: &[Profile]) -> Result<()> {
    let mut stmt = c.prepare(
        "SELECT p.id FROM attributed_voices p
         WHERE p.library=?1 AND p.model=?2 AND p.decision IS NULL AND NOT p.needs_review
         ORDER BY p.id",
    )?;
    let mut rows = stmt.query(params![library, MODEL])?;
    for profile in profiles {
        if rows
            .next()?
            .map(|r| r.get::<_, String>(0))
            .transpose()?
            .as_ref()
            != Some(&profile.id)
        {
            return Err("voice eligibility changed; retry grouping".into());
        }
    }
    if rows.next()?.is_some() {
        return Err("new profiles available; retry grouping".into());
    }
    Ok(())
}

fn root(parents: &mut [usize], mut i: usize) -> usize {
    while parents[i] != i {
        parents[i] = parents[parents[i]];
        i = parents[i];
    }
    i
}

fn group(
    profiles: &[Profile],
    threshold: f64,
    mut check: impl FnMut() -> Result<()>,
) -> Result<VoiceGroups> {
    let mut parents: Vec<_> = (0..profiles.len()).collect();
    let mut degree = vec![0usize; profiles.len()];
    let mut minima = vec![1.0f64; profiles.len()];
    let mut budget = 65536;
    for (i, a) in profiles.iter().enumerate() {
        for (j, b) in profiles[..i].iter().enumerate() {
            budget -= 1;
            if budget == 0 {
                check()?;
                budget = 65536;
            }
            if a.stream == b.stream {
                continue;
            }
            let score = a.cosine(b);
            if score >= threshold {
                let x = root(&mut parents, i);
                let y = root(&mut parents, j);
                parents[x.max(y)] = x.min(y);
                for k in [i, j] {
                    degree[k] += 1;
                    minima[k] = minima[k].min(score);
                }
            }
        }
    }
    let mut components = BTreeMap::<usize, Vec<usize>>::new();
    for i in 0..profiles.len() {
        components.entry(root(&mut parents, i)).or_default().push(i);
    }
    let mut suggested = Vec::new();
    let mut unlinked = Vec::new();
    for members in components.values() {
        // A connected chain is insufficient. Require every cross-recording
        // pair and reject competing slots or consent events in one recording.
        let mut streams = BTreeMap::new();
        let consistent = members.iter().all(|&i| {
            let p = &profiles[i];
            let key = (&p.grant, p.speaker);
            let (slot, n) = streams.entry(&p.stream).or_insert((key, 0usize));
            *n += 1;
            *slot == key
        });
        let ids = members.iter().map(|&i| profiles[i].id.clone());
        if consistent
            && streams.len() > 1
            && members
                .iter()
                .all(|&i| degree[i] == members.len() - streams[&profiles[i].stream].1)
        {
            suggested.push(Suggestion {
                profiles: ids.collect(),
                recordings: streams.len(),
                minimum_cosine: members.iter().map(|&i| minima[i]).fold(1.0, f64::min),
            });
        } else {
            unlinked.extend(ids);
        }
    }
    unlinked.sort();
    check()?;
    Ok(VoiceGroups {
        schema: "voice-groups.v1",
        model: MODEL,
        threshold,
        suggested,
        unlinked,
        confirmed: Vec::new(),
        needs_review: Vec::new(),
    })
}

pub(super) fn review_candidates(
    c: &Connection,
    library: &str,
    ids: &std::collections::HashSet<&str>,
) -> Result<Vec<Suggestion>> {
    let mut profiles = load(c, library)?;
    profiles.retain(|p| ids.contains(p.id.as_str()));
    Ok(group(&profiles, THRESHOLD, || Ok(()))?.suggested)
}

impl Vault {
    pub fn voice_groups(&self, library: &str) -> Result<VoiceGroups> {
        let profiles = load(&self.0, library)?;
        let mut result = group(&profiles, THRESHOLD, || {
            still_eligible(&self.0, library, &profiles)
        })?;
        // Rebuild from live members on every pass. No stale centroid can outlive a source.
        let mut confirmed = BTreeMap::<String, Vec<String>>::new();
        let mut q = self.0.prepare(
            "SELECT id,decision FROM attributed_voices
            WHERE library=? AND model=? AND (decision IS NOT NULL OR needs_review) ORDER BY id",
        )?;
        let mut rows = q.query(params![library, MODEL])?;
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            if let Some(key) = row.get::<_, Option<String>>(1)? {
                confirmed.entry(key).or_default().push(id);
            } else {
                result.needs_review.push(id);
            }
        }
        result.confirmed = confirmed.into_values().collect();
        Ok(result)
    }
}

#[cfg(test)]
mod evaluation;

#[cfg(test)]
mod tests {
    use super::*;

    fn point(id: &str, stream: &str, angle: f64) -> Profile {
        Profile {
            id: id.into(),
            stream: stream.into(),
            grant: stream.into(),
            speaker: 1,
            vector: Zeroizing::new(vec![angle.cos(), angle.sin()]),
        }
    }

    #[test]
    fn an_ambiguous_bridge_never_combines_two_voices() -> Result<()> {
        let profiles = [
            point("a", "1", 0.),
            point("b", "2", 0.3),
            point("c", "3", 0.6),
            point("d", "4", 2.),
            point("e", "5", 2.1),
        ];
        let out = group(&profiles, THRESHOLD, || Ok(()))?;
        assert_eq!(out.unlinked, ["a", "b", "c"]);
        assert_eq!(out.suggested.len(), 1);
        assert_eq!(out.suggested[0].profiles, ["d", "e"]);
        assert!(group(&profiles, THRESHOLD, || Err("withdrawn".into())).is_err());
        Ok(())
    }

    #[test]
    fn no_same_recording_links_or_competing_slots() -> Result<()> {
        let mut profiles = [
            point("a", "1", 0.),
            point("b", "1", 0.1),
            point("c", "2", 0.2),
        ];
        assert!(
            group(&profiles[..2], THRESHOLD, || Ok(()))?
                .suggested
                .is_empty()
        );
        let out = group(&profiles, THRESHOLD, || Ok(()))?;
        assert_eq!(out.suggested[0].recordings, 2);
        assert_eq!(out.suggested[0].profiles.len(), 3);
        profiles[1].speaker = 2;
        assert_eq!(group(&profiles, THRESHOLD, || Ok(()))?.unlinked.len(), 3);
        profiles[1].speaker = 1;
        profiles[1].grant = "other".into();
        assert_eq!(group(&profiles, THRESHOLD, || Ok(()))?.unlinked.len(), 3);
        Ok(())
    }
}
