# Operator runbook

Start with the [platform evidence](platforms.md). Use disposable synthetic
data until you have validated the target, permissions and recovery plan.
Keep the timeline on the operator machine. Do not expose this development
build to the public internet.

## Clean install drill

From a fresh trusted checkout on Linux or macOS, install stable Rust, a C
toolchain, Make, Perl, Python 3.10+ and OpenSSL 3 on PATH. Use Cargo's default
target directory. The first build needs dependency access. The drill needs
only loopback and opens no microphone, browser or model.

```sh
cargo build --locked -p omni-cli
cargo build --locked -p omni-capture --example fixture
python3 scripts/operator-smoke.py
```

The [drill](../scripts/operator-smoke.py) creates a private temporary home,
a separate key and a short-lived loopback certificate. It pairs one device,
uploads 12 synthetic packets over WSS and fetches 5,760 mono frames at
24 kHz through authenticated timeline playback. It archives all 12 chunks,
backs up **before** revocation, revokes the device, exports policy and restores
into a new home. The old upload and reader credentials must fail. A fresh
reader must get the same bytes and lose access after removal. Temporary
profiles and credentials are removed on exit.

Expected output, reproduced on macOS ARM64 and a fresh Debian 13 ARM64
container with Rust 1.98.1 on Linux. The Linux runtime used a non-root UID,
read-only checkout, temporary storage and disabled external networking.

```text
12 acknowledged, zero pending
PASS: 11520 PCM bytes matched before archive and after restore, old access denied
```

A nonzero exit fails the drill. This checks returned PCM, not a loudspeaker,
a physical microphone or a separate machine's network. For Windows use the
[MSVC build](deployment.md#standalone) and run
`cargo test --locked -p omni-cli --test upload` for a narrower check.

## Provision a persistent test profile

Run the following in a private shell on the operator host. Use fresh paths.
For a separate capture device, transfer only its upload token, the endpoint
and the public trust anchor over a trusted channel. Keep the vault key and
TLS private key off clients and workers.

```sh
umask 077
cargo build --release --locked -p omni-cli
export PATH="$PWD/target/release:$PATH"
export OMNI_HOME="$HOME/omni-lab"
secrets="$HOME/omni-lab-secrets"
mkdir -m 700 "$secrets"
export OMNI_KEY_FILE="$secrets/vault.key"
omni init
omni keygen "$OMNI_KEY_FILE"
omni pair desk-01 --library demo --token-file "$secrets/desk.token"
omni add-reader operator --library demo --out "$secrets/reader.key"
```

1. Stop on any error. Preserve the external vault key in separate protected
   recovery storage. The database and its backups depend on it. Never
   regenerate a missing key over an existing profile.
2. Configure [TLS in config.json](ingest.md#configure-a-test-server) with
   absolute certificate and private key paths. Use a certificate valid for
   the exact host. Start on loopback. For LAN or Tailscale, choose the
   private address explicitly, enable remote access and restrict the firewall
   to approved peers. The network does not replace certificate checks.
3. Start `omni server` in a dedicated terminal. In another shell with the
   same PATH, OMNI_HOME and OMNI_KEY_FILE run `omni status`. Check
   `curl --fail --cacert /private/ca.pem https://127.0.0.1:8787/health`
   with your actual trust anchor and address. Health alone cannot prove ingest.
4. Follow [desktop pairing or mobile setup](audio-capture.md#desktop).
   Obtain permission from everyone present before starting. Verify the
   selected route, indicator, rate and channels. Record a short approved
   sample, pause, resume and stop. Resume creates a separate recording.
   Check acknowledgements and wait for zero pending bytes before retiring
   a profile. If the OS interrupts input, check the route before restarting.
5. Start `omni timeline` in another operator shell. Open its printed loopback
   URL locally, enter reader ID `operator` and the contents of the reader
   key file. Select the recording and play a known range. Compare duration
   and gaps against the client log. [Playback](timeline.md) is independent
   of transcripts. Close the listener with Ctrl-C after use.
6. Optionally run `omni archive --library demo RECORDING_ID` with the actual
   ID and replay the same range. Check the [format limits](platforms.md#audio-limits)
   before interpreting a partial conversion.

## Enable a worker

Keep capture running independently. On a separate trusted worker, review
the license, hardware and pinned revision in `python -m deploy.packs manifest`.
Prepare the matching [ASR](transcription.md) or [diarization](diarization.md)
runtime. Follow [offline installation](model-packs.md#install-and-select)
to verify weights and run the descriptor check before issuing work.

[Lease one committed range](deployment.md#dispatch-a-job) with the matching
model and configuration digest. Give the worker only the short-lived grant,
server address and public CA. Verify the submitted range and revision before
scaling up. On failure, stop new leases, let old leases expire, roll back to
a previously installed [reviewed revision](model-packs.md#failure-and-rollback)
and regenerate the descriptor. Keep the job's model ID consistent. Require
[participant consent](consent.md) separately for voice matching.

## Upgrade and restore

1. Drain client queues and jobs. Stop readers, scheduled tasks and all
   other writers. Run `omni stop` and confirm the server has exited.
   Preserve the compatible binary, configuration and TLS material separately.
2. Use new destinations on protected storage. The following example assumes
   private backup and ledger directories already exist. The backup contains
   the capture vault only. Re-export policy to a **new** path after every
   deletion or deadline change. Keep an independent record of the latest
   export and expire backup copies under the [backup policy](recovery.md).

   ```sh
   omni backup /backup/baseline.db
   omni recovery-policy /ledger/policy-001.db
   ```

3. Test the candidate binary on a separate offline host or isolated profile.
   Use the original vault key and the latest confirmed policy. Substitute
   a newer export below if any changes followed the backup. If freshness
   is unknown, stop. A stale export can miss a later deletion.

   ```sh
   restored="$HOME/omni-restore-test"
   omni --home "$restored" restore /backup/baseline.db --policy /ledger/policy-001.db
   omni --home "$restored" add-reader audit --library demo --out "$secrets/audit.key"
   omni --home "$restored" timeline
   ```

4. Confirm a retained range matches, a known deletion stays absent and old
   credentials fail. A restore resets access. Configure TLS again, issue
   new device IDs and readers, and renew consent before enabling voice
   profiles. For [managed storage](managed.md), restore to a standalone
   profile first and import into a fresh namespace.
5. After rehearsal, upgrade the stopped working copy under maintenance
   with the verified binary. Opening the vault can migrate it. Repeat health,
   upload, playback and revocation checks before admitting clients. If they
   fail, isolate the candidate, retain the failed copy for diagnosis and
   recover the untouched baseline with its compatible binary and current
   policy. Account for any newer writes before cutover. Never downgrade
   a migrated vault in place.

## Incident response

| Symptom | Containment and recovery | Verify before resuming |
| --- | --- | --- |
| Lost recorder | Run `omni revoke desk-01` immediately. Treat queued device data as exposed. Pair a replacement with a new ID and new queue. | The old token must fail. Revocation cannot erase a lost device. |
| Reader or integration leak | For a single leaked [integration grant](integrations.md), revoke it from the issuing account. For a compromised account, run `omni remove-reader operator` immediately. | Retry a scoped read and confirm denial. Inventory copies already delivered. |
| Growing queue or TLS error | Pause before overflow. Preserve the endpoint, credential and queue together. Check disk, quota, clock, certificate and private route. | Resume only after trust succeeds. Check pending bytes, acknowledgements and gaps. Never fill missing audio with silence. |
| Database damage or key exposure | Isolate the host and stop writes. Restrict backups and retrieve the protected key. Follow the restore drill on a trusted host. | Restore retains the original encryption key. If compromised, keep affected data isolated pending a separately validated migration. A lost key without a copy prevents recovery. |
| Deletion request | Review the [deletion preview](deployment.md#retention-and-deletion), confirm the intended recording, then export fresh policy. | Verify absence from playback, search and a staged restore. Track offline copies separately. |
