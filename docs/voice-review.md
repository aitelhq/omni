# Review recurring voices locally

Use this operator interface on the vault host. It requires a configured
`OMNI_KEY_FILE`, [participant consent](consent.md) and existing
[embeddings](embeddings.md) from at least two recordings. The command
does not record audio or load an inference model.

```sh
omni review --library demo
```

Open the printed link in a trusted browser on the same machine. Keep the
terminal private. The URL grants playback and naming access to this library.
The page removes the token from the address bar and keeps it in memory.
Use **Refresh** inside the page to update the list. After a browser reload,
open the original link again. Stop the command with Ctrl+C when finished.
Sessions end after one hour.

## Review workflow

1. Choose **Suggested** and select an anonymous group. Voice numbers and
   illustrations are navigation aids. They do not identify a person.
2. Play clips from different recordings. Each waveform shows peak levels
   within the authorized span. The short recording ID and source offset
   help locate the passage. Stop playback by pressing the same button.
3. If all clips belong to the same person, enter a name and choose
   **Confirm name**. The server checks that the exact group still exists
   before saving. A change in eligibility or a competing decision can
   require another review. If uncertain, leave the group unconfirmed.
4. Check **Confirmed**. On the operator host, `omni listening --library demo
   RECORDING_ID` includes the name in `voice_names` alongside the original
   job, speaker slot and half-open frame range. The same decision applies
   to every listed source, including earlier recordings. It does not
   label unrelated speech, future recordings or later model revisions.

Names are stored separately from inference results in the encrypted vault.
The review list excludes confirmed spans from new proposals and applies
the [grouping rule](voice-groups.md) to remaining playable spans.
A confirmed group can retain a single eligible clip. Editing, splitting
and merging decisions are tracked in [#23](https://github.com/aitelhq/omni/issues/23).

## Access and retention

The review process binds only to a random port on 127.0.0.1. It checks
the Host header and uses a new session secret unrelated to device or
worker tokens. It serves its own assets and sends no requests to third
parties. There is no remote sign-in or multi-user access control.
Do not proxy this listener or forward its port.

The browser polls for changes every 15 seconds while visible. Each waveform
and playback request checks the session list and current eligibility in the
vault. Only the stored span can be requested. Audio, text or profile expiry
hides affected clips and blocks new reads even before a sweep. Expiring
audio alone can leave the name on a separately retained listening timeline.
Consent withdrawal and profile deletion cascade to the affected name rows.
A browser can finish playing bytes already delivered. Close the page when
finished and do not share session links or screen captures of private data.

## Development

The Rust binary embeds the English client in `apps/review`. Regenerate
the checked-in JavaScript after editing TypeScript, then rebuild the CLI.

```sh
npx --yes --package typescript@5.9.3 tsc -p apps/review
cargo build --locked -p omni-cli
cargo test --locked -p omni-cli --test review
cargo test --locked -p omni-storage people_policy
```

To check the browser workflow with synthetic fixtures, provision two or
more recordings with matching eligible embeddings. Verify play and stop,
confirm a name, reopen the link and inspect the earlier recording snapshots.
Expire one recording and check that its old clip URL fails while remaining
authorized clips still play. Never use private recordings in public fixtures.
