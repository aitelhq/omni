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
