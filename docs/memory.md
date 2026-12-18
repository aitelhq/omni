# Local memory

Use a [timeline session](timeline.md). POST to
`/api/recordings/{id}/summary` with the session bearer. The local Rust
worker ranks exact sentences from retained final transcripts by average
term frequency, deduplicates them and returns up to five in source order.
Each claim includes the recording, job and half-open frame interval.
A missing usable passage produces an empty list with `uncertain: true`.
This extractive baseline does not infer facts or validate ASR accuracy.

The encrypted vault records excerpts and the algorithm revision alongside
the source artifact. A later completed pass for the same range invalidates
older excerpts. Every request recomputes the selection from live sources.
Removing a recording or sweeping expired text cascades to its excerpts.
