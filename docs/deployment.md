# Foundation deployment and worker jobs

This is a development build. Use synthetic recordings. A checksum worker exercises the same job and storage boundaries that future speech workers will use. No GPU model, microphone application or public playback endpoint ships here.

## Standalone

Use stable Rust, a C toolchain, Perl and Make for the bundled SQLCipher and OpenSSL build. Windows builds use MSVC and native Perl. From the workspace root, build for the host and run a test profile.

```sh
cargo build --release --locked -p omni-cli
export OMNI_HOME="$HOME/.omni-test"
./target/release/omni init
./target/release/omni server
```

Copy the release binary to a compatible host. On Windows the file is `target\release\omni.exe`. The CLI needs no running database service, model or Python interpreter. Use [encrypted ingest](ingest.md) to configure TLS, a separate storage key and an upload credential. Stop the server and take a backup before upgrading. Opening a version-one capture vault installs schema version two in a transaction. Earlier binaries will reject that vault.

## Linux container and offline verification

BuildKit downloads dependencies during the build. Preload the resulting images before running offline. The server runs as UID and GID 65532 and uses a writable local volume at `/state`. Keep secrets on a separate mount. A default loopback health server can run without any network interface beyond loopback.

```sh
docker build -t omni-stage3:dev .
docker run --rm --read-only --cap-drop=ALL --security-opt=no-new-privileges \
  --network=none -v omni-state:/state omni-stage3:dev
```

For TLS, mount a private directory with the certificate and keys at `/secrets:ro`, grant read access to UID 65532 and set `OMNI_KEY_FILE=/secrets/key`. Configure the container paths in the profile. Use a private network with explicit ingress rules for remote devices. Leaving the network disabled confines access to the container network namespace. Stop the container with `docker stop`. The image uses SIGINT for graceful shutdown.

For a repeatable offline test, build the server above and run the following commands. Use Python 3.10+, Docker and OpenSSL on the host.

```sh
docker build --target worker -t omni-stage3-worker:dev .
docker build -f deploy/Dockerfile.test -t omni-stage3-fixture:dev .
python3 deploy/smoke.py
```

The test creates temporary credentials and volumes. It uploads two synthetic recordings over WSS, replaces the server container with the same volumes and checks both recordings. It leases a range crossing chunk boundaries, submits a checksum twice and checks rejection of an unrelated job and an expired lease. The worker has a read-only root filesystem, no capabilities, no server volumes and only a public test certificate mounted. Its network namespace is shared with a server launched with networking disabled. The test checks that only loopback exists and that an outbound connection fails. It removes the temporary containers and volumes on exit.

## Dispatch a job

Operators enqueue and lease work locally. Run these commands with the same profile and vault key as the server. Save this example in `job.json` and substitute an existing recording ID from the upload handshake, the correct library, a fully committed range and the lowercase SHA-256 digest of the worker configuration. The example digest represents empty input.

```json
{
  "library": "demo",
  "recording": "RECORDING_ID",
  "start": 0,
  "end": 4800,
  "operation": "checksum",
  "model": "fixture-v1",
  "config_digest": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
}
```

```sh
omni enqueue job.json
omni lease --library demo --operation checksum --ttl 120 --out /private/worker/lease.json
python3 deploy/worker.py --host localhost:8787 --ca /private/worker/ca.pem < /private/worker/lease.json
```

Use a new private file outside the profile for each lease. Transfer only that grant and the public trust anchor to a trusted worker, then remove the grant after use. Never share storage keys, device tokens, database paths or Docker control sockets. Running the Python script directly assumes a trusted machine. For a separate host, enforce outbound restrictions in its container or network policy. Allow only the configured server. A token limits API access and cannot prevent a compromised host from copying assigned plaintext.

The oldest eligible job for that library and operation receives a fresh secret for 1 to 3,600 seconds. Reissue the lease command to reclaim expired work after a crash. The previous token stops working. One job covers a half-open range of sample frames up to 4 MiB. The unique key includes the stream, range, operation, model revision and configuration digest. Audio remains in the source table.

- Send the lease token as a Bearer credential over verified HTTPS. Use the server address from trusted configuration.
- `GET /v1/jobs/{id}/input` returns only the granted bytes as interleaved s16le PCM. The grant supplies rate and channel count. Reads stop on completion.
- `POST /v1/jobs/{id}/result` accepts up to 64 KiB of JSON with library, recording, start, end and output. Output types are `checksum` with `sha256`, `transcript` with `text` for transcribe, or `speaker` with `label` for diarize. The worker is responsible for the accuracy of its result. The server checks scope, type and bounds and returns 204. Repeating an identical result within the lease succeeds. Conflicting writes fail.
- This version stores one result per job. Automatic scheduling, hardware negotiation, streaming revisions and real ASR or diarization adapters are later work.

## Retention and deletion

Use `omni preview --library demo RECORDING_ID` to see counts, bytes, active jobs, retention deadlines and playback availability. The confirmation digest covers this impact report. Review it again if counts change.

`omni retention --library demo RECORDING_ID --audio-until UNIX_SECONDS` sets an absolute UTC deadline. Use `--text-until` and `--profile-until` independently. Omitted classes keep their settings. No deadlines are set by default. Deadlines in the past purge immediately. Expired classes cannot be reactivated. The TLS server sweeps every minute. Use `omni sweep` while offline. Expiring audio blocks new access, cancels unfinished work and retains separately permitted text. See [participant consent](consent.md) for profile retention, withdrawal and the reset of voice permissions on restore.

Only after reviewing the impact, use `omni delete --library demo RECORDING_ID --confirm DIGEST`. The live database records a deletion marker and removes the source, pending work, derived records and index entries atomically. Late writes fail. This does not recall previously delivered bytes or erase offline backups. Restoring an older snapshot can restore deleted data. Reconcile deletions before opening any restored archive. Automatic deletion replay across backups is tracked in [#47](https://github.com/aitelhq/omni/issues/47).

## Native release candidates

On a clean checkout of the intended commit, build on each target host.
The rehearsal matrix covers Linux, macOS and Windows on x86-64 and ARM64.
Each job needs native Rust, Python 3 and OpenSSL with Ed25519 support.

```sh
cargo fetch --locked
python3 deploy/bundle.py candidate --private /private/signing.pem --public /trusted/public.pem
python3 deploy/bundle.py candidate --public /trusted/public.pem
```

Keep the signing key outside the checkout. Distribute the trusted public
key independently. The verifier authenticates the manifest, checks the
host target and compares the full archive digest before installation.
The build runs an intentional tamper check and tests a fresh extraction
with the offline lifecycle and loopback TLS replay fixtures. Discard
outputs from any failed run. The manual workflow uses throwaway keys and
publishes no release binaries. Publish only candidates with independently
verified platform evidence and an approved release signature.
