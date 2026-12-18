# Offline model packs

The Python 3.12 Metal workers accept a private store of reviewed GGUF files.
Capture and server processes need no weights or native inference libraries.

## Prepare the worker

Run `python -m deploy.packs manifest` from the trusted Omni checkout. The
catalog in `deploy/packs.py` pins the upstream repository, file, revision,
SHA-256, byte count, license, languages, runtime and hardware for each key.
An empty language list means the speaker worker takes no language hint.
The 8 GiB ASR and 4 GiB diarization physical memory checks are conservative
admission settings. Peak usage, concurrent capacity and minimum viable RAM
remain unmeasured.

Review the licenses and provision the Python environment, trusted native
libraries and weights separately using the [ASR](transcription.md) and
[diarization](diarization.md) build guides. Transfer the files to the worker
before disconnecting. Verify the checkout and native code through your
distribution channel. The installer tests runtime compatibility by running
inference. It cannot authenticate a library or prove its build revision.
Never load a library supplied by untrusted media. Signed distribution of
Omni releases remains a separate deployment task.

## Install and select

Use a dedicated operator-owned directory on local storage outside the server
home. Keep BRIDGE, LIB and the dynamic library search path from the build
guides. Set ASR_MODEL and MODEL to the local ASR and diarization GGUF files.
The following commands require no download, grant or microphone.

```sh
umask 077
export OMNI_PACKS="$HOME/.omni-models"
python -m deploy.packs --root "$OMNI_PACKS" install asr asr "$ASR_MODEL" --runtime "$BRIDGE"
python -m deploy.packs --root "$OMNI_PACKS" install diarization diarization-initial "$MODEL" --runtime "$LIB"
python -m deploy.packs --root "$OMNI_PACKS" install diarization diarization "$MODEL" --runtime "$LIB"
python -m deploy.packs --root "$OMNI_PACKS" status diarization
python -m deploy.asr --packs "$OMNI_PACKS" --describe
python -m deploy.diarization --packs "$OMNI_PACKS" --describe
```

The [initial GGUF revision](https://huggingface.co/nvidia/Nemotron-3-Diarization/tree/f667ed73aee57d40cc39428eb768b4fd87a0a29e)
and [current pin](https://huggingface.co/nvidia/Nemotron-3-Diarization/tree/52a432672732425e4c19765b9fec9b5810e6f4ba)
share the same weight digest. This exercises a revision change with identical
inference behavior. ASR has one approved revision. Add new keys through code
review and keep old keys immutable while workers or queued jobs reference them.

Use `--packs "$OMNI_PACKS"` in place of `--model "$MODEL"` for both descriptor
generation and running grants. Direct file mode retains the original default
pins. Each process snapshots one revision and verifies its weights before
reading audio. Drain jobs before switching, refresh the adapter descriptor
and use its model ID for new jobs. For recovery pass the active catalog key
to `python -m deploy.recover --pack KEY` alongside the usual arguments.
Old grants keep their model ID. A mismatched grant fails before download.

## Failure and rollback

The installer serializes writes, reserves room for another full copy plus
1 MiB of headroom, verifies the staged bytes and runs one second of synthetic
silence in a subprocess with a 120 second timeout. Only after success does
it publish the digest-addressed file and atomically replace the worker's
active and previous keys. Failed probes leave the existing selection intact.
Reinstalling the same key preserves rollback history. Files remain on disk
for readers and rollback. Monitor storage as revisions accumulate.

If a later workload fails, pause dispatch and restore the last selection.

```sh
python -m deploy.packs --root "$OMNI_PACKS" rollback diarization --runtime "$LIB"
python -m deploy.diarization --packs "$OMNI_PACKS" --describe
```

Rollback rechecks and probes the previous file before switching. Repeat to
switch back. A missing or damaged previous file leaves the selection unchanged.
Reinstall a known good key from verified media if needed. Existing recordings
and results remain untouched.

Run `python -m unittest deploy.test_packs` on Linux or macOS with Python 3.12.
For the [recovery smoke test](reconciliation.md), select both default keys
and export OMNI_PACKS to exercise the installed models.
