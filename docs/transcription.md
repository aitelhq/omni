# Local streaming transcription

The optional Apple Silicon worker uses [Nemotron 3.5 ASR Streaming 0.6B](https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b/tree/ea30d66debe3740a08b573244286791d423d6b3e) Q8_0 (OpenMDW 1.1) through NeMo-Speech.cpp on Metal. See [the evaluation](https://github.com/aitelhq/omni/pull/62) for language and latency tradeoffs. Model weights stay on the worker.

A single invocation reads one scoped grant, downloads a complete committed range of at most 4 MiB over HTTPS and feeds the decoder in 100 ms blocks. Live mode emits intermediate JSON lines during inference. Backfill emits only the final line. Model initialization and the input download happen on each invocation. This version does not keep a connection open for future microphone frames.

For offline installation and revision changes, see [model packs](model-packs.md).

## Build on the worker

Run from a trusted checkout with Python 3.12 in a virtual environment. Use CMake 3.26+, Clang, Ninja, SentencePiece development files and the Hugging Face CLI. Choose private absolute paths outside the checkout. Review the upstream code and license before installation.

```sh
umask 077
export WORK="$(mktemp -d)"
export NEMO="$WORK/nemo" BRIDGE="$WORK/bridge.dylib"
export MODEL="$WORK/nemotron-3.5-asr-streaming-0.6b.q8_0.gguf"
python -m pip install -r deploy/asr/requirements.txt
hf download nvidia/nemotron-3.5-asr-streaming-0.6b "$(basename "$MODEL")" --revision ea30d66debe3740a08b573244286791d423d6b3e --local-dir "$WORK"
git clone https://github.com/NVIDIA/NeMo-Speech.cpp.git "$NEMO"
(
  cd "$NEMO"
  git checkout 745f1fc2bcee76df5a1640a3a924280d5cb461d6
  git submodule update --init llama.cpp third_party/cpp-httplib
  cmake --preset metal-asr -DNEMO_SPEECH_BUILD_CLI=OFF
  cmake --build --preset metal-asr --target nemo_speech_asr_c
)
B="$NEMO/build/metal-asr/bin"
clang -Wall -Werror -dynamiclib -I"$NEMO/include" deploy/asr/bridge.c \
  -L"$B" -lnemo_speech_asr_c -Wl,-rpath,"$B" -o "$BRIDGE"
python -m deploy.asr --describe > "$WORK/adapter.json"
python -m deploy.asr --digest ko
```

## Dispatch and read results

Give the operator the descriptor and configuration digest. Use `ko` or `en` for a known language. Use `--digest ko en` with both languages in the manifest for automatic detection. A language switch can still lose words. The worker verifies the model hash and rejects mismatched configuration before fetching audio.

On the operator host, use the [deployment profile](deployment.md) and [worker dispatch](workers.md). Set ADAPTER to the descriptor file, DIGEST to the output above and RECORDING to a demo recording with at least 240000 contiguous frames. Use a new private grant path outside the server home.

```sh
umask 077
jq -n --arg recording "$RECORDING" --arg digest "$DIGEST" --slurpfile a "$ADAPTER" \
  '{library:"demo",recording:$recording,start:0,end:240000,operation:"transcribe",model:$a[0].model,config_digest:$digest}' > job.json
JOB_ID=$(omni enqueue job.json)
jq -n --arg id "$JOB_ID" --slurpfile a "$ADAPTER" \
  '{library:"demo",job_id:$id,mode:"live",languages:["ko"],hardware:["metal"],adapters:$a}' > request.json
omni dispatch request.json --out "$GRANT_FILE"
```

Send the grant privately to the selected worker. Keep server keys, other grants and the vault outside its reach. Supply the trusted CA and host independently. Restrict network access to the server. Treat stdout as private transcript data and apply the same retention policy to any temporary copies.

```sh
python -m deploy.asr --host "$OMNI_HOST" --ca "$CA_FILE" --model "$MODEL" --bridge "$BRIDGE" < "$GRANT_FILE"
```

## Timing and replay

- Source intervals are half-open frame indices across all channels. Downmix signed 16-bit PCM to mono and resample the worker copy from 8–384 kHz to 16 kHz. Map every decoder offset directly to the source clock with integer rounding and the job origin. The final end is always the exact submitted end. Word offsets are model estimates.
- Replace previous text by job ID and increasing revision within a lease. On retry discard the expired attempt's provisional state. Partial ends track decoded audio. Only a successful server commit produces a final event. The encrypted artifact stores text, word ranges and final revision under the original job. A silent result can have empty text and no words.
- For ordered PCM windows, `timeline.transcribe` verifies identical overlap and processes each contiguous run once. A gap starts a new resampler and decoder. Schedule separate jobs on either side of missing audio. The server rejects jobs spanning holes.
- Pipe JSON lines from one recording and one model configuration to `python -m deploy.asr --timeline`. This offline view ignores interims, rejects conflicting retries and retains original word positions and uncovered ranges. Earlier windows own overlapping audio. Separate decoding passes can disagree near a boundary, so use contiguous PCM replay for exact reproduction.

## Verify

Run `python -m unittest deploy.asr.test_timeline` for CPU-only checks. For the optional end-to-end test, build `cargo build --locked -p omni-cli`, install `websockets==17.4` and provide the fixture directory generated by [the benchmark](https://github.com/aitelhq/omni/pull/62). With MODEL and BRIDGE exported, run `python -m deploy.asr.smoke "$DATA"`. This creates a temporary loopback server and uploads two 44.1 kHz stereo clips with a 12347-frame gap. Expect one rejected cross-gap request. It compares original bytes, replays overlapping inputs and verifies that completed grants lose read access. No microphone is opened.
