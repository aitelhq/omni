# Local timeline

Use a private operator home and external vault key as described in the
[deployment guide](deployment.md). Create one account per reader.

```sh
omni add-reader alex --library demo --out /private/alex.key
omni timeline
```

Use only the printed loopback address. Keep the key private and outside the
data directory. Do not proxy this HTTP listener. POST JSON to `/api/login`
with `id` and the hex `secret` from the file. Send the returned token as
`Authorization: Bearer TOKEN` for up to 15 minutes. POST `/api/logout` to
invalidate the session. Run `omni remove-reader alex` to revoke every
session and disable login. Restoring a snapshot removes reader accounts.

- POST `/api/recordings` with `{"limit":25}`. Send the returned non-null
  `next` object as `after` on the next page. Pages contain up to 100 records
  ordered by server creation second and recording ID. Legacy dates use zero.
- GET `/api/recordings/{id}` for committed ranges, gaps between ranges,
  speaker names and jobs. Append `/segments/{job}` for one job.
- POST to the recording's `/preview` or `/play` with `{"start":0,"end":16000}`
  for a half-open sample interval. Read signed little-endian interleaved PCM
  with `x-rate` and `x-channels`. Requests are limited to 5 or 30 seconds
  respectively and 4 MiB. Missing or expired frames cannot be played.

The server derives the library from the account on every read. Unknown
and inaccessible resources return the same 404. Revocation takes effect
on the next request. Clients must discard previously delivered data.

## Transcript search

POST `/api/search` with a nonempty `query`. Optional filters are `speaker`
(a confirmed name), `recording`, and half-open `start` and `end` sample
offsets within each recording. The server returns up to 100 matches.
For example, `{"query":"인공 지능 Omni","speaker":"Alex"}` also finds
“인공지능 omni”. Matching ignores whitespace and case. Word-aligned
results cover the matched words. If word text and transcript disagree,
the entire final range is returned to avoid inventing timestamps.

Only the latest completed job per exact source interval is searchable.
The encrypted index is scanned within the reader's library. To remove
superseded entries and reconstruct the index, run `omni rebuild-search`
as the operator. The rebuild runs in one transaction across all libraries.

## Browser client

Open the printed URL, sign in and select a recording. Search for a phrase
and optionally enter a confirmed speaker name. Select a match to start at
its first aligned word. Use the position control for context. Playback
stops at a gap. Select a later passage to resume on the other side.

The view checks the selected recording every five seconds while visible.
It shows committed revisions and processing state. In-flight hypotheses
from a worker's private event pipe are not persisted or exposed. Speaker
names indicate spans intersecting the line. Unknown speakers, overlapping
turns, gaps and unavailable media are identified separately.

After editing the client, run `tsc -p apps/timeline` and rebuild the CLI.
