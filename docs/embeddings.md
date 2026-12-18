# Local voice embeddings

Use the optional `omni embed` command on the operator host after
[participant opt-in](consent.md) and [recording-local diarization](diarization.md).
A speaker slot alone never authorizes a profile. Verify who spoke the selected
span, including whether the diarizer missed another voice. Skip uncertain cases.

## Prepare offline inference

The CPU adapter uses NVIDIA's [TitaNet Large](https://huggingface.co/nvidia/speakerverification_en_titanet_large)
([CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)), converted to ONNX
by [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx/releases/tag/speaker-recongition-models).
Review the upstream terms before use. The model card reports English benchmarks.
Successful extraction on synthetic Korean and English speech does not establish
speaker identification accuracy for either language.

On a connected preparation machine with Python 3.12, choose an absolute private
WORK directory outside the repository. Use a compatible machine and wheel set.
Transfer the files before running on the private host.

```sh
umask 077
python3.12 -m pip download --only-binary=:all: -r deploy/voice/requirements.txt -d "$WORK/wheels"
curl -fL https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/nemo_en_titanet_large.onnx -o "$WORK/titanet.onnx"
```

On the operator host, install from the reviewed wheels.

```sh
python3.12 -m venv "$WORK/voice"
PY="$WORK/voice/bin/python"
"$PY" -m pip install --no-index --find-links "$WORK/wheels" -r deploy/voice/requirements.txt
```

The CLI embeds the worker script and runtime pins at build time. It verifies
package versions and the weight SHA-256
`d51abcf31717ef28162f26acb9d44dd4127c3d44c9b8624f699f3425daca8e77`
before native model loading. Protect the interpreter, wheels and model directory
from modification. This adapter runs separately from the Metal model store.
The base server image does not ship Python or weights.

## Select a source

Use the external vault key and the same server profile as the consent command.
Get the current grant ID from `omni consent-status --library demo p-42`.
Use `omni listening --library demo RECORDING_ID` to find the completed
diarization job and turn. Save a private request of at most 4 KiB in
`span.json`. Substitute the actual IDs and source frame indices.

```json
{
  "library": "demo",
  "participant": "p-42",
  "grant": "ACTIVE_CONSENT_EVENT_ID",
  "job": "DIARIZATION_JOB_ID",
  "turn": {"speaker": 1, "start": 16000, "end": 96000}
}
```

```sh
omni embed span.json --python "$PY" --model "$WORK/titanet.onnx"
```

The response contains only the profile ID, versioned model identifier and
`reused` flag. Keep the receipt private. A rejected span exits with an error
and creates no vector. Select another clear span if needed.

## Eligibility and quality policy v1

- Require live audio, speaker results and profile permissions for the same
  library, participant and consent event. The half-open interval must lie
  inside a single matching turn with no overlap in that job. Use contiguous
  PCM lasting 3–12 seconds and at most 4 MiB.
- Reject if at least 0.5% of interleaved samples reach 99% of full scale.
  Average channels, subtract the mean and resample to 16 kHz with soxr HQ.
  Require RMS of at least −40 dBFS. In complete 20 ms frames, require the
  90th percentile of power to be at least four times the 10th percentile.
  This rejects many stationary signals. These heuristics can still miss noise.
- WebRTC VAD mode 2 must detect speech in at least 60% of complete frames
  and at least 100 frames (two seconds). The full accepted interval is
  embedded. Review these initial thresholds with representative recordings.

## Persistence and verification

Only the selected PCM, format and model configuration go to a trusted local
child via pipes and arguments. The CLI clears the inherited environment except
for Windows SystemRoot and limits the child to 90 seconds. This is process
separation, not an OS security sandbox. Restrict outbound access separately.
Withdrawal cannot recall bytes already sent. The vault rechecks authorization
after inference and rejects results from revoked or replaced grants.

The encrypted vault records the grant, job, slot, exact span, model digest
and preprocessing revision with each normalized 192-dimensional little-endian
float32 vector. Concurrent retries can compute twice but commit one row per
key. A different job or grant is a distinct source. Comparisons require the
same revision and byte length. Bump the model identifier for incompatible
processing changes. Automatic grouping and threshold calibration are tracked
in [#21](https://github.com/aitelhq/omni/issues/21).

Run `cargo test --locked -p omni-storage` and
`"$PY" -m unittest deploy.voice.test_worker`. For an end-to-end check,
build the debug CLI, install `websockets==17.4` in the test environment
and supply synthetic single-speaker 16 kHz mono PCM16 WAV files with 3–12
seconds of speech. The fixture supplies known turns, starts a temporary TLS
server and checks extraction, reuse and withdrawal without opening a microphone.

```sh
cargo build --locked -p omni-cli
"$PY" -m deploy.voice.smoke "$WORK/titanet.onnx" ko.wav en.wav
```
