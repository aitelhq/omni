-- Independent of the audio codec migration.
CREATE TABLE IF NOT EXISTS consent_events (
    id TEXT PRIMARY KEY,
    library TEXT NOT NULL,
    participant TEXT NOT NULL,
    scope TEXT NOT NULL CHECK(scope='voice_profile_and_matching'),
    decision TEXT NOT NULL CHECK(decision IN ('allow','decline','withdraw','restore_reset')),
    evidence TEXT NOT NULL,
    recorded_at INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
CREATE INDEX IF NOT EXISTS consent_history ON consent_events(library,participant);
CREATE TABLE IF NOT EXISTS voice_grants (
    id TEXT PRIMARY KEY REFERENCES consent_events(id),
    library TEXT NOT NULL,
    participant TEXT NOT NULL,
    UNIQUE(library,participant)
) STRICT;
-- One row per authorized source. NULL means that work is pending.
CREATE TABLE IF NOT EXISTS voice_profiles (
    id TEXT PRIMARY KEY,
    grant_id TEXT NOT NULL REFERENCES voice_grants(id) ON DELETE CASCADE,
    job TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    speaker INTEGER NOT NULL,
    first_sample INTEGER NOT NULL,
    end_sample INTEGER NOT NULL,
    model TEXT NOT NULL,
    embedding BLOB
) STRICT;
CREATE INDEX IF NOT EXISTS voice_owner ON voice_profiles(grant_id);
CREATE INDEX IF NOT EXISTS voice_span ON voice_profiles(grant_id,job,speaker,first_sample,end_sample,model);
CREATE INDEX IF NOT EXISTS voice_source ON voice_profiles(job);
CREATE TABLE IF NOT EXISTS voice_matches (
    id TEXT PRIMARY KEY,
    lhs TEXT NOT NULL REFERENCES voice_profiles(id) ON DELETE CASCADE,
    rhs TEXT NOT NULL REFERENCES voice_profiles(id) ON DELETE CASCADE,
    score REAL
) STRICT;
CREATE INDEX IF NOT EXISTS voice_left ON voice_matches(lhs);
CREATE INDEX IF NOT EXISTS voice_right ON voice_matches(rhs);
CREATE VIEW IF NOT EXISTS eligible_profiles AS
    SELECT p.*,g.library,j.stream FROM voice_profiles p
    JOIN voice_grants g ON g.id=p.grant_id
    JOIN jobs j ON j.id=p.job JOIN lifetimes l ON l.stream=j.stream
    WHERE (l.profile_until IS NULL OR l.profile_until>unixepoch())
      AND (p.embedding IS NOT NULL OR
        (l.audio_removed=0 AND (l.audio_until IS NULL OR l.audio_until>unixepoch())
         AND (l.text_until IS NULL OR l.text_until>unixepoch())));
