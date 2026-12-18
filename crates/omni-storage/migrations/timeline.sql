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
