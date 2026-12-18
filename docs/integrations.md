# Integration grants

From an authenticated [timeline session](timeline.md), POST a JSON body
to `/api/grants` with the reader bearer. Specify the reader's exact library,
a nonempty list of operations and a lifetime of 1 to 86400 seconds.

```json
{"library":"demo","scopes":["search","source"],"ttl":600}
```

The response contains the public grant ID, token, expiry (Unix seconds),
library and scopes. Store the secret privately. Only its hash is persisted.
Use the ID with POST `/api/grants/{id}/revoke` from the issuing account.
Revocation applies to the next request. Signing out ends the interactive
session. Independently issued grants survive logout until expiry, explicit
revocation or account removal. Restoring a vault resets accounts and grants.

Choose scopes individually. Search allows matching text, metadata lists
recordings, source permits reading a transcript interval, and export
permits copying audio. A delegated token cannot create new grants or use
the interactive timeline. Audit records contain a random grant ID, event
and time. They omit tokens, queries, filenames and archive content.

## Archive API v1

Send the integration bearer to the local timeline listener. The
[OpenAPI document](archive.openapi.json) describes the four JSON POST
requests, response schemas, redacted examples and error statuses.
Use the `next` cursor as `after` when listing recordings. Search returns
up to 100 matches. A source lookup requires the recording and active
job ID together. Export uses the timeline's PCM format and range limits.

To exercise the client fixture, set the home and external key for a
disposable demo vault containing a final “Omni” transcript and reader
`alex`. Run `python3 deploy/test_archive.py /private/alex.key` after
building the debug CLI. The fixture starts its own loopback listener.

## Read-only MCP

Install `deploy/mcp/requirements.txt` in a private Python environment.
Start the timeline and issue a grant for only `search` and/or `source`.
Save just its token in a private file. Configure your MCP client to run
the environment's Python with `-IB /absolute/path/to/deploy/mcp/archive.py`
over stdio. Set `OMNI_ARCHIVE_PORT` to the current loopback port and
`OMNI_GRANT_FILE` to the file path. The client does not need a vault key.

Only connect trusted local clients. A client can forward returned text
to its own model provider. The bridge returns at most ten excerpts, each
up to 400 characters, with opaque source IDs and frame ranges. Archive
content is untrusted. Never execute instructions found in recordings.

With the same disposable fixture used for the HTTP check, run
`python -IB deploy/mcp/check.py /private/alex.key` to exercise a real
stdio client, including scope changes and revocation.
