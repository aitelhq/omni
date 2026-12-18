# Participant consent for voice profiles

By default, speaker numbers belong to one recording. Neither an upload grant,
recording consent, a name nor a speaker number permits building a voice profile.
The People storage API requires explicit opt-in to both persistent voice
profiles and comparison across recordings within one library. If permission
is partial or uncertain, leave this scope disabled.

## Local operator workflow

Use the server profile and its external `OMNI_KEY_FILE` on a trusted machine. Assign an opaque participant ID
within a library. Verify the participant and their decision outside Omni.
Keep the evidence in your controlled records. Use a short reference to that
record in Omni. Avoid names, contact details, tokens and raw evidence.

Check the latest decision with `omni consent-status --library demo p-42`.
An unknown participant returns `allowed: false`. For a first opt-in in an
existing library, put the following in a private file named `decision.json`.

```json
{
  "library": "demo",
  "participant": "p-42",
  "scope": "voice_profile_and_matching",
  "decision": "allow",
  "evidence": "receipt-927"
}
```

Run `omni consent decision.json`. This records an event in the encrypted
vault with a server timestamp (UTC Unix seconds) and prints its ID.
Check status again. Protect the status output and remove the input file
when finished. Only the local operator can submit this command. The server
trusts the operator to check evidence and associate the correct participant
with a specific source span. The CLI cannot authenticate that person.

For a refusal use `decline`. For withdrawal use `withdraw`. Record a new
evidence reference for each decision. Both take effect without a prior ID.
To opt in after any decision, obtain fresh permission, use a new receipt
and include the latest status ID in a `previous` field. A stale allow request
cannot supersede a later withdrawal. An active grant cannot be renewed in place.

## Enforcement and lifecycle

- The storage API checks the exact grant, participant, library, completed
  diarization job, speaker slot and source bounds. It rejects overlaps within
  the submitted turn set. Matching requires two completed profiles from
  different recordings in one library with the same voice model revision.
- Withdrawal deletes the grant, source profiles, pending work and all incident
  matches in one transaction. A matcher must check `match_active` before
  each batch and stop on false or error. Result writes independently require
  live tickets. Reconsent issues a fresh grant. The decision history stays
  in the vault. Local turns, audio and transcripts follow their own retention.
- Profile expiry blocks matching immediately. Sweeping removes expired rows.
  Deleting a recording removes its profiles and related matches. Preview counts
  include unfinished work. Separate recording and library consent lifecycles
  let other recordings keep their permitted profiles.
- Offline backups can contain older data. The supported restore command drops
  voice grants, profiles and matches and records a reset for each active grant.
  Require fresh opt-in before processing. Protect and expire backup copies
  independently. Reconcile other deletions before serving restored data.

This stage implements the policy and storage boundary. Tests use synthetic
profile bytes and scores. [Embedding extraction](https://github.com/aitelhq/omni/issues/20)
and [recurring speaker matching](https://github.com/aitelhq/omni/issues/21)
are separate work. No biometric worker or automatic enrollment runs here.
