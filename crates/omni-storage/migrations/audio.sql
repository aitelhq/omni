ALTER TABLE chunks ADD COLUMN codec TEXT NOT NULL DEFAULT 'pcm' CHECK(codec IN ('pcm','flac'));
ALTER TABLE chunks ADD COLUMN original_bytes INTEGER;
ALTER TABLE chunks ADD COLUMN timing TEXT;
PRAGMA user_version=3;
