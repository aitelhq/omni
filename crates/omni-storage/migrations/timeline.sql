CREATE TABLE IF NOT EXISTS readers(
    id TEXT PRIMARY KEY, library TEXT NOT NULL, digest BLOB UNIQUE NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS reader_sessions(
    digest BLOB PRIMARY KEY, reader TEXT NOT NULL REFERENCES readers(id) ON DELETE CASCADE,
    expires INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS reader_owner ON reader_sessions(reader);
CREATE TABLE IF NOT EXISTS timeline_dates(
    stream TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    created INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;
INSERT OR IGNORE INTO timeline_dates(stream,created) SELECT id,0 FROM sessions;
CREATE TRIGGER IF NOT EXISTS timeline_date AFTER INSERT ON sessions BEGIN
    INSERT INTO timeline_dates(stream) VALUES(NEW.id);
END;

-- Match the reconciliation worker's last-enqueued completed revision rule.
CREATE VIEW IF NOT EXISTS active_transcripts AS
WITH ranked AS (
 SELECT j.id,j.stream,j.first_sample,j.end_sample,d.library,s.recording,a.content,
        row_number() OVER (PARTITION BY j.stream,j.first_sample,j.end_sample ORDER BY j.rowid DESC) AS priority
 FROM jobs j JOIN sessions s ON s.id=j.stream JOIN devices d ON d.id=s.device
 JOIN lifetimes l ON l.stream=j.stream JOIN artifacts a ON a.id=j.id AND a.job=j.id
 WHERE j.operation='transcribe' AND j.state='done' AND a.class='text'
 AND (l.text_until IS NULL OR l.text_until>unixepoch())
)
SELECT * FROM ranked WHERE priority=1;

-- Derived material is attached to a final artifact, never to a reader.
CREATE TABLE IF NOT EXISTS summary_spans(
    artifact TEXT PRIMARY KEY REFERENCES artifacts(id) ON DELETE CASCADE,
    model TEXT NOT NULL,
    excerpt TEXT NOT NULL
) STRICT;
CREATE TRIGGER IF NOT EXISTS discard_old_summary AFTER UPDATE OF state ON jobs
WHEN NEW.state='done' AND NEW.operation='transcribe'
BEGIN
 DELETE FROM summary_spans WHERE artifact IN
 (SELECT id FROM jobs WHERE stream=NEW.stream AND first_sample=NEW.first_sample
  AND end_sample=NEW.end_sample AND operation='transcribe' AND rowid<NEW.rowid);
END;

CREATE TABLE IF NOT EXISTS text_vectors(
 artifact TEXT PRIMARY KEY REFERENCES artifacts(id) ON DELETE CASCADE,
 model TEXT NOT NULL,
 vector BLOB NOT NULL CHECK(length(vector)=1536)
) STRICT;
CREATE TRIGGER IF NOT EXISTS discard_old_vector AFTER UPDATE OF state ON jobs
WHEN NEW.state='done' AND NEW.operation='transcribe'
BEGIN
 DELETE FROM text_vectors WHERE artifact IN
 (SELECT id FROM jobs WHERE stream=NEW.stream AND first_sample=NEW.first_sample
  AND end_sample=NEW.end_sample AND operation='transcribe' AND rowid<NEW.rowid);
END;

CREATE TABLE IF NOT EXISTS integrations(
 id TEXT PRIMARY KEY,
 reader TEXT NOT NULL REFERENCES readers(id) ON DELETE CASCADE,
 digest BLOB UNIQUE NOT NULL,
 scopes TEXT NOT NULL,
 expires INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS integration_owner ON integrations(reader);
CREATE TABLE IF NOT EXISTS integration_audit(
 grant_id TEXT NOT NULL,
 event TEXT NOT NULL,
 occurred INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;

CREATE TABLE IF NOT EXISTS visuals(
 id TEXT PRIMARY KEY,
 stream TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
 frame INTEGER NOT NULL,
 descriptor TEXT NOT NULL,
 png BLOB NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS visual_frame ON visuals(stream,frame);
CREATE VIEW IF NOT EXISTS visible_images AS
 SELECT v.*,d.library,s.recording FROM visuals v JOIN sessions s ON s.id=v.stream
 JOIN devices d ON d.id=s.device JOIN lifetimes l ON l.stream=s.id
 WHERE l.audio_removed=0 AND (l.audio_until IS NULL OR l.audio_until>unixepoch())
 AND (l.text_until IS NULL OR l.text_until>unixepoch());

CREATE TABLE IF NOT EXISTS image_text(
 image TEXT PRIMARY KEY REFERENCES visuals(id) ON DELETE CASCADE,
 regions TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS recovery_identity(
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), origin TEXT NOT NULL, revision INTEGER NOT NULL
) STRICT;
INSERT OR IGNORE INTO recovery_identity VALUES(1,lower(hex(randomblob(32))),0);
CREATE TRIGGER IF NOT EXISTS deletion_revision AFTER INSERT ON deletions BEGIN
 UPDATE recovery_identity SET revision=revision+1;
END;
CREATE TRIGGER IF NOT EXISTS retention_revision AFTER UPDATE ON lifetimes BEGIN
 UPDATE recovery_identity SET revision=revision+1;
END;
