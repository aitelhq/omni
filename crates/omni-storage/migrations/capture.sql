CREATE TABLE devices(
    id TEXT PRIMARY KEY,
    library TEXT NOT NULL,
    digest BLOB UNIQUE NOT NULL,
    revoked INTEGER DEFAULT 0 NOT NULL,
    quota INTEGER NOT NULL CHECK(quota > 0),
    used INTEGER DEFAULT 0 NOT NULL CHECK(used BETWEEN 0 AND quota)
) STRICT;
CREATE TABLE sessions(
    id TEXT PRIMARY KEY,
    recording TEXT UNIQUE NOT NULL,
    device TEXT NOT NULL REFERENCES devices(id),
    format TEXT NOT NULL,
    conversion TEXT NOT NULL,
    next_seq INTEGER DEFAULT 0 NOT NULL
) STRICT;
CREATE INDEX sessions_device ON sessions(device);
CREATE TABLE chunks(
    stream TEXT NOT NULL REFERENCES sessions(id),
    seq INTEGER NOT NULL,
    first_sample INTEGER NOT NULL,
    end_sample INTEGER NOT NULL,
    pcm BLOB NOT NULL,
    PRIMARY KEY(stream,seq)
) STRICT;
PRAGMA user_version=1;
