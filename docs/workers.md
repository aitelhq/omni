# Worker dispatch v1

Use `omni dispatch` for a specific queued or expired job. The operator supplies a local manifest of trusted adapters in preference order. Rust compares capabilities inside the same database transaction that issues the lease. A mismatch returns an unsupported capability error before issuing a grant or incrementing the attempt counter. Selection requires no network access.

## Inspect the reference worker

```sh
python3 -IB deploy/worker.py --describe --adapter stream > stream.json
python3 -IB deploy/worker.py --describe --adapter batch > batch.json
```

Each document describes a single adapter. Version 1 matches the stored operation, exact model revision, PCM encoding and output schema. The operator lists the hardware available to this worker pool. Each requested language must be present in the adapter's language list. Use an empty request list for language-independent work. A live request requires an explicit `live` mode. A backfill request requires `backfill`. Adapters can advertise both.

## Dispatch one range

Start a private server and enqueue a checksum job with model `fixture-v1` as in [the deployment guide](deployment.md). Use the job ID printed by `omni enqueue`. From the same directory as the two descriptors, run the following with a new private grant path outside the server home.

```sh
jq -n --arg job "$JOB_ID" --slurpfile offline batch.json --slurpfile live stream.json \
  '{library:"demo",job_id:$job,mode:"live",languages:[],hardware:["cpu"],adapters:[$offline[0],$live[0]]}' > request.json
omni dispatch request.json --ttl 120 --out "$GRANT_FILE"
```

The manifest is capped at 64 KiB and 128 unique adapter IDs. The first compatible descriptor wins. The example selects `checksum-stream` even though the batch adapter appears first. The CLI prints the selection without the token. The private grant binds one job, its source range and the selection. Deliver that grant only to the selected worker. A descriptor cannot supply a command, host or credential.

On the worker, supply the server address and trusted certificate independently. Run the worker isolated from the server's keys, state and other grants. The example uses a single-use grant on stdin.

```sh
python3 -IB deploy/worker.py --adapter stream --host "$OMNI_HOST" --ca "$CA_FILE" < "$GRANT_FILE"
```

The reference worker verifies the selection before opening a connection. It emits newline-delimited JSON on stdout. Each `checksum.v1` event includes the job ID, half-open sample range, monotonically increasing revision, cumulative SHA-256 digest and final flag. Live mode reads the authorized PCM in blocks of up to 256 sample frames. Batch mode emits only the final event. The final event follows server acceptance. Intermediate events are provisional and stay on stdout. This version streams results for bounded, already durable ranges. Continuous microphone input, speech decoding and persistent partial transcript revisions are separate stages.

The existing `omni lease` command remains available for operation-based FIFO dispatch. Legacy checksum grants use the default batch worker.

## Verification

Run `cargo test --workspace --locked` and the container procedure in [deployment.md](deployment.md). The offline smoke test discovers both adapters without network access, routes live and backfill jobs across PCM chunk boundaries and compares each emitted digest with the expected input prefix.

For Korean and English transcription on Apple Silicon, see [local streaming transcription](transcription.md).

For independent recording-local speaker turns, see [diarization](diarization.md).

For a combined operator view and recovery plans, see [listening reconciliation](reconciliation.md).
