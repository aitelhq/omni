# Recording-local diarization

Run the optional [Nemotron 3 Diarization](https://huggingface.co/nvidia/Nemotron-3-Diarization/tree/52a432672732425e4c19765b9fec9b5810e6f4ba) Q8_0 worker on Apple Silicon. The weights use OpenMDW 1.1. The standalone Sortformer stream consumes PCM directly. No speech recognizer, transcript, enrollment or voice lookup is involved.

For offline installation and revision changes, see [model packs](model-packs.md).

## Scope and privacy

One process handles **one recording** from sample zero. Pass all its contiguous grants in order as newline-separated JSON on standard input, then close input. Each grant authorizes at most 4 MiB of committed PCM. For long recordings use multiple ranges. A single resampler and a single model stream preserve speaker slots across boundaries. Split recordings at unrecoverable gaps. Reject a missing prefix, gap, duplicate range, format change or second recording before fetching audio.

The tuple `(library, recording, speaker)` identifies a local track. Slots 1–8 can be reused by unrelated people in different recordings. The model may still confuse speakers or assign multiple slots to the same person. Do not infer identity from a slot. The worker keeps its acoustic cache in memory until stream closure and never exports embeddings, names or profiles. The server accepts turns containing only an integer slot and half-open source sample range. Different speakers can overlap. Duplicate activity for the same slot is rejected. The encrypted artifacts follow text retention and do not enter the transcript search index. Source audio and timings remain sensitive.

In live mode each JSON line replaces the previous snapshot for the recording. The worker decodes bounded, already uploaded ranges. It does not wait for future microphone data. Backfill emits only the final snapshot. At EOF the worker splits turns at grant boundaries without renumbering. Each job commits separately. A failed later submission can leave earlier artifacts committed. Do not treat a partial batch as complete. The final line appears only after all jobs succeed. Ensure leases cover the full run and each result fits 64 KiB. There is no persistent identity cache for resuming a failed stream.

## Setup

Use Python 3.12 with a virtual environment, CMake, Ninja, Clang, SentencePiece development files and the Hugging Face CLI. Build the shared library in a trusted private directory and keep it there. Its filename includes ASR because the upstream C ABI serves multiple pipelines. Only the standalone diarization symbols are called.

```sh
umask 077
export WORK="$(mktemp -d)"
export NEMO="$WORK/nemo"
export MODEL="$WORK/Nemotron-3-Diarization.q8_0.gguf"
python -m pip install -r deploy/diarization/requirements.txt
hf download nvidia/Nemotron-3-Diarization "$(basename "$MODEL")" --revision 52a432672732425e4c19765b9fec9b5810e6f4ba --local-dir "$WORK"
git clone https://github.com/NVIDIA/NeMo-Speech.cpp.git "$NEMO"
(
  cd "$NEMO"
  git checkout 745f1fc2bcee76df5a1640a3a924280d5cb461d6
  git submodule update --init llama.cpp third_party/cpp-httplib
  cmake --preset metal-asr -DNEMO_SPEECH_BUILD_CLI=OFF
  cmake --build --preset metal-asr --target nemo_speech_asr_c
)
export LIB="$NEMO/build/metal-asr/bin/libnemo_speech_asr_c.dylib"
python -m deploy.diarization --describe > "$WORK/adapter.json"
python -m deploy.diarization --digest standard
```

Give the operator the descriptor and digest. Use the [dispatch workflow](workers.md) on the operator host. Set ADAPTER and DIGEST from the worker, RECORDING to an existing recording in the demo library and END to the end frame of the first range. Put the grant outside the server home.

```sh
umask 077
jq -n --arg id "$RECORDING" --argjson end "$END" --arg digest "$DIGEST" --slurpfile a "$ADAPTER" \
  '{library:"demo",recording:$id,start:0,end:$end,operation:"diarize",model:$a[0].model,config_digest:$digest}' > job.json
JOB_ID=$(omni enqueue job.json)
jq -n --arg id "$JOB_ID" --slurpfile a "$ADAPTER" \
  '{library:"demo",job_id:$id,mode:"live",hardware:["metal"],languages:[],adapters:$a}' > request.json
omni dispatch request.json --out "$GRANT_FILE"
```

Deliver only the scoped grants to the isolated worker. Keep the vault and operator keys inaccessible and limit egress to the trusted server. Supply the host and CA independently. Keep stdout private and expire temporary copies along with the recording.

```sh
python -m deploy.diarization --library "$LIB" --model "$MODEL" --host "$OMNI_HOST" --ca "$CA_FILE" < "$GRANT_FILE"
```

## Evaluation

Use the [AMI Meeting Corpus](https://groups.inf.ed.ac.uk/ami/corpus/) by the AMI Consortium ([CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)), via [diarizers-community/ami](https://huggingface.co/datasets/diarizers-community/ami/tree/8cdaae2eaf968f3b000b6eb1204ab9b8db006ed0). The benchmark extracts seconds 60–120 of the first six single distant microphone test meetings in shard zero. Reference IDs are remapped independently for each clip. No audio or speaker identity is included in the report.

```sh
python -m unittest deploy.diarization.test_turns
python -m pip install pyarrow==26.0.1 soundfile==0.14.0 websockets==17.4
export AMI="$WORK/test.parquet"
curl -fLsS https://huggingface.co/datasets/diarizers-community/ami/resolve/8cdaae2eaf968f3b000b6eb1204ab9b8db006ed0/sdm/test-00000-of-00003.parquet -o "$AMI"
python -m deploy.diarization.benchmark "$AMI" "$LIB" "$MODEL"
cargo build --locked -p omni-cli
python -m deploy.diarization.smoke "$AMI"
```

All six conversations compare library defaults (standard) against adjusted segmentation (responsive). Use the same digest across all grants. To try the second setting, use `--digest responsive`. It uses onset 0.4, offset 0.3, 100 ms padding on both sides, 150 ms minimum gap and 120 ms minimum duration. Inputs are replayed at real time in 160 ms blocks.

Score 10 ms frame midpoints with no forgiveness collar, including overlap. Choose the one-to-one speaker permutation maximizing correct speaker time per meeting. DER is the sum of missed, false-alarm and confused speaker frames divided by reference speaker frames. Overlap detection counts frames where both the annotation and prediction contain at least two speakers, regardless of identity. For correctly assigned speaker frames, measure the delay from frame end to the earliest snapshot where the final slot remains active through flush. Pool durations before computing DER and use nearest-rank p95 over delays. Missed and confused assignments contribute to DER and have no successful latency observation. This measures model assignment stability during paced replay. It excludes startup, network, storage and final commit time.
