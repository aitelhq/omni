CREATE INDEX chunk_samples ON chunks(stream,first_sample);
CREATE TABLE lifetimes (
    stream TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    audio_until INTEGER, text_until INTEGER, profile_until INTEGER,
    audio_removed INTEGER NOT NULL DEFAULT 0
) STRICT;
INSERT INTO lifetimes(stream) SELECT id FROM sessions;
CREATE TRIGGER session_lifetime AFTER INSERT ON sessions
BEGIN
    INSERT INTO lifetimes(stream) VALUES(NEW.id);
END;

CREATE TABLE jobs (
    id TEXT PRIMARY KEY,
    stream TEXT NOT NULL REFERENCES sessions(id),
    first_sample INTEGER NOT NULL CHECK(first_sample>=0),
    end_sample INTEGER NOT NULL CHECK(end_sample>first_sample),
    operation TEXT NOT NULL CHECK(operation IN ('transcribe','diarize','checksum')),
    model TEXT NOT NULL,
    config_digest TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued' CHECK(state IN ('queued','leased','done','cancelled')),
    lease_hash BLOB,
    expires INTEGER,
    attempts INTEGER NOT NULL DEFAULT 0,
    UNIQUE(stream,first_sample,end_sample,operation,model,config_digest)
) STRICT;
CREATE INDEX pending_jobs ON jobs(operation,state,expires);
CREATE TABLE artifacts (
    id TEXT PRIMARY KEY,
    job TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    parent TEXT,
    class TEXT NOT NULL CHECK(class IN ('text','profile','audio')),
    content TEXT NOT NULL,
    UNIQUE(id,job,class),
    FOREIGN KEY(parent,job,class) REFERENCES artifacts(id,job,class) ON DELETE CASCADE
) STRICT;
CREATE INDEX lineage ON artifacts(job);
CREATE INDEX children ON artifacts(parent);
CREATE TABLE result_index (
    artifact TEXT PRIMARY KEY REFERENCES artifacts(id) ON DELETE CASCADE,
    payload TEXT NOT NULL
) STRICT;
CREATE TABLE deletions (
    recording TEXT PRIMARY KEY,
    deleted_at INTEGER NOT NULL
) STRICT;
PRAGMA user_version=2;
