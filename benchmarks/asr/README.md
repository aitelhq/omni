# Local streaming ASR benchmark

Compare two pinned adapters on the same prerecorded speech. This benchmark runs independently of the Omni server and capture apps. It never opens a microphone. Keep the raw audio, models and hypotheses outside the repository.

## Inputs and attribution

[Google FLEURS](https://huggingface.co/datasets/google/fleurs/tree/70bb2e84b976b7e960aa89f1c648e09c59f894dd), Conneau et al., [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The preparation script checks SHA-256 for both development archives and TSVs. In original TSV order it takes the first recording for each of 21 distinct prompt IDs per locale with 3–9 seconds of audio. It converts to 16 kHz mono little-endian float32 PCM.

- Pair 1 warms each model. Exclude it from accuracy and latency.
- Pairs 2–11 supply ten Korean and ten US English clips.
- Pairs 12–21 supply ten mixed clips. Join different recordings with 250 ms of silence and alternate the starting language. These are splices of read speech, with possible speaker changes. They cannot establish performance on spontaneous code-switching, meetings, overlap or noise.

## Reproduce on Apple Silicon

Use Python 3.12 in an isolated environment, FFmpeg, Clang, CMake, Ninja and SentencePiece development files. The measured run used Python 3.12.3, FFmpeg 9.0.1 and SentencePiece 0.2.0. Install the pinned dependencies from this directory. Review the model licenses and trusted Python source before running. The Kanana adapter imports model code from the snapshot and loads its hash-checked streaming encoder class without the vLLM server. Use a private directory with no unrelated Python modules.

| Adapter | Model license | Runtime |
| --- | --- | --- |
| [Kanana 2 O 1.3B](https://huggingface.co/kakaocorp/kanana-2-o-1.3b/tree/5112669c1f031c13c2e648c23fdaaa6e33ad88e3) | [Kanana Open License](https://huggingface.co/kakaocorp/kanana-2-o-1.3b/blob/5112669c1f031c13c2e648c23fdaaa6e33ad88e3/LICENSE) | MPS, FP16 decoder and FP32 audio tower, greedy, stop mass 0.5, 480 ms blocks, 1 s of synthetic silence at flush |
| [Nemotron 3.5 ASR Streaming 0.6B](https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b/tree/ea30d66debe3740a08b573244286791d423d6b3e) | [OpenMDW 1.1](https://openmdw.ai/license/1-1/) | NeMo-Speech.cpp C ABI, Metal, Q8_0, RNNT right context 1, 100 ms pushes and stream finish |

```sh
python -m pip install -r requirements.txt
export DATA="$(mktemp -d)"
export KANA="$DATA/kana" NEMO="$DATA/nemo"
export GGUF="$DATA/nemotron-3.5-asr-streaming-0.6b.q8_0.gguf"
hf download kakaocorp/kanana-2-o-1.3b --revision 5112669c1f031c13c2e648c23fdaaa6e33ad88e3 --local-dir "$KANA"
hf download nvidia/nemotron-3.5-asr-streaming-0.6b "$(basename "$GGUF")" --revision ea30d66debe3740a08b573244286791d423d6b3e --local-dir "$DATA"
git clone https://github.com/NVIDIA/NeMo-Speech.cpp.git "$NEMO"
(
  cd "$NEMO"
  git checkout 745f1fc2bcee76df5a1640a3a924280d5cb461d6
  git submodule update --init llama.cpp third_party/cpp-httplib
  cmake --preset metal-asr -DNEMO_SPEECH_BUILD_CLI=OFF
  cmake --build --preset metal-asr --target nemo_speech_asr_c
)
bash run.sh
```

To reuse cached files, set the four absolute paths and rerun the last command. The benchmark overwrites its own outputs in DATA. After fixture preparation, replay and scoring can run offline. Run `python -m unittest` here for CPU-only metric tests.

## Mixed-language control

The primary run uses a Korean hint for mixed clips. The second run replays only the same warmup and ten mixed clips in fresh processes. Nemotron uses `auto`. Kanana receives an explicit instruction to retain both original languages without translating. The control tests sensitivity to the language setting. Keep both results visible even when the second setting performs worse. Each model's `switch` object in `report.json` contains this separate measurement.

The original run on an Apple M3 Max with 64 GiB of unified memory is tracked in [issue #14](https://github.com/aitelhq/omni/issues/14) through its linked benchmark PR. The report retains per-clip hashes, frame counts, edit counts and timings. Store raw JSONL hypotheses separately.

## Interpretation

Each adapter runs alone in a fresh process. Use English hints for English and Korean hints for Korean and mixed clips, including English-first pairs. Adapters receive no reference text. A monotonic clock gates input by sample position. The first-text timer starts before per-clip initialization and stops at the first nonempty decoded text (including provisional text), excluding model load. This includes leading silence. Tail latency is completion time minus source duration. Report nearest-rank p95 per group, which equals the maximum for ten samples. Count missing first text separately and exclude it from latency percentiles. Peak RSS is the process high-water mark on macOS including warmup, in bytes. It does not isolate GPU allocations.

Apply Unicode NFKC and case folding to both sides, remove straight and curly apostrophes and turn other non-alphanumeric characters into spaces. Preserve digits and spelling variants. Use the normalized TSV reference (column four). Sum Levenshtein edits and divide by total reference units per group. Korean CER counts non-space code points. English WER counts words. Mixed error rate counts individual Hangul syllables and contiguous runs of other alphanumerics. A missing script flag detects the absence of Hangul or ASCII letters. It can miss translations that leave a single name in English.

Select the lowest error rate for the intended language mix subject to the deployment's memory and p95 budgets. Check missed language switches and delayed finalization before choosing a default. Compare adapters as configured, including their different chunk sizes and precision. Re-evaluate on consented conversational speech before deployment.
