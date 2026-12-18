# Reconcile a recording after interruption

The operator can combine [transcripts](transcription.md) with [speaker turns](diarization.md) while capture continues. The supplied local recovery preset uses Nemotron 3.5 ASR Streaming 0.6B and Nemotron 3 Diarization Q8_0 with standard segmentation. Other adapters remain selectable by explicit job and capability manifests. Installing Omni does not download weights, start workers or grant microphone access.

## Read the current conversation

Run from the repository root with Python 3.12, the matching Omni CLI on PATH, and the operator's existing private server profile and key. Never send the operator snapshot to a worker. The output includes private text. Keep it out of public logs and apply the recording's retention policy to any copies.

```sh
python -m deploy.reconcile --library demo "$RECORDING"
python -m deploy.reconcile --library demo "$RECORDING" --follow < "$EVENT_PIPE"
```

The first command reads committed results only. The second reads a trusted local JSONL stream of worker events for one recording. It emits the initial view and a replacement snapshot for each input event. It refreshes the vault on each event, including final notifications. Without events, run the first command again to refresh. A client should replace its view by library and recording and update segments by their source-range ID. Do not append each revision to a transcript.

- `omni listening --library demo "$RECORDING"` reads committed source ranges and result metadata in one vault transaction. Text retention and library scope apply. Tokens, lease hashes, PCM and profiles are excluded.
- All ranges use half-open original sample frames. Each segment keeps its own text and word timings. The `speakers` array lists every slot intersecting that interval. An empty list means no available assignment. Two overlapping speakers do not establish which of them uttered a particular word.
- Provisional results are memory-only. Match the job and attempt against active leases. Ignore stale revision numbers and prior attempts. A final must already exist in the vault. For a correction, enqueue the same range with a different model revision or configuration digest. The most recently enqueued completed result for that exact range wins even if completion order differs. For distinct overlapping ASR windows, the earlier window owns the overlap. Use equal bounds to replace a whole sentence. Later speaker snapshots replace earlier turns in their covered ranges, including silence.
- `missing` reports committed frames without a final for each operation. `pending` includes queued, active and expired work, including older configurations. Replaying a snapshot never changes the underlying artifacts. A missing source interval stays a gap.

## Plan and enqueue recovery

```sh
python -m deploy.recover --library demo "$RECORDING" --asr ko en
python -m deploy.recover --library demo "$RECORDING" --asr ko en --enqueue
python -m deploy.recover --library demo "$RECORDING" --speakers --enqueue
```

Omit `--enqueue` for a read-only plan. Use just `ko` or `en` when the language is known. The planner waits for the operator to retry after any active leases for that operation expire. Each proposed job covers at most 30 seconds and 4 MiB. Compatible queued and expired jobs keep their IDs. Repeated enqueue requests for identical work reuse the vault's unique job key.

Dispatch returned IDs with [the scoped dispatch workflow](workers.md). Use the same language list for ASR and an empty list for speaker processing. Run ASR grants individually. Feed the diarizer all grants in the returned order, one JSON object per line. If the plan contains a non-null `generation`, pass that value to `python -m deploy.diarization --generation "$GENERATION"` alongside its ordinary arguments. It identifies a fresh replay after a previous speaker prefix committed. Replaying from zero preserves a single speaker namespace without exporting a voice profile. Audio gaps block speaker replay until the missing data returns. Expired source audio cannot be reprocessed.

Recovery is operator-triggered. The CLI does not supervise processes or renew leases. Run the planner again if more data arrived during processing. Full views are intended for local development and currently read all result history on each refresh.

## Verification

Run `python -m unittest deploy.test_reconcile` and `cargo test --workspace --locked`. For the optional local GPU exercise, build the debug CLI and set up both workers and the [AMI benchmark](diarization.md). Set ASR_MODEL to the ASR weights, BRIDGE to the ASR bridge, MODEL to the diarization weights and LIB to the standalone C library. Run `python -m deploy.recovery_smoke "$AMI"`.

The test sends a one-minute meeting at 200 ms intervals over one temporary WSS session. It kills a test-owned ASR process after a partial, checks contiguous acknowledgements before and after the kill, redispatches the expired lease and processes new audio. It seeds a silent committed speaker prefix to exercise recovery and verifies that subsequent assignments preserve text, overlap and segment IDs. A fresh operator process must reconstruct the same final view. No microphone is involved.
