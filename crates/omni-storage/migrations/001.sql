CREATE TABLE libraries (
    id TEXT PRIMARY KEY CHECK(length(trim(id)) > 0)
) STRICT;

CREATE TABLE recordings (
    library_id TEXT NOT NULL REFERENCES libraries(id),
    id TEXT NOT NULL CHECK(length(trim(id)) > 0),
    PRIMARY KEY (library_id, id)
) STRICT;

CREATE TABLE streams (
    library_id TEXT NOT NULL,
    recording_id TEXT NOT NULL,
    id TEXT NOT NULL CHECK(length(trim(id)) > 0),
    rate_hz INTEGER NOT NULL CHECK(rate_hz > 0),
    channels INTEGER NOT NULL CHECK(channels > 0),
    PRIMARY KEY (library_id, id),
    FOREIGN KEY (library_id, recording_id) REFERENCES recordings(library_id, id)
) STRICT;

CREATE TABLE sample_ranges (
    library_id TEXT NOT NULL,
    stream_id TEXT NOT NULL,
    sequence INTEGER NOT NULL CHECK(sequence >= 0),
    start_sample INTEGER NOT NULL CHECK(start_sample >= 0),
    end_sample INTEGER NOT NULL CHECK(end_sample > start_sample),
    PRIMARY KEY (library_id, stream_id, sequence),
    FOREIGN KEY (library_id, stream_id) REFERENCES streams(library_id, id)
) STRICT;
