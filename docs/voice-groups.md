# Recurring voice suggestions

Run `omni voice-groups --library demo` on the operator host with the external
vault key. The command uses existing [consented embeddings](embeddings.md).
It requires no reference phrase, enrollment recording or network service.
The operator still verifies participation and source attribution during extraction.

The private JSON response uses schema `voice-groups.v1`. Each entry in
`suggested` contains opaque profile IDs, a distinct recording count and
the lowest cross-recording cosine similarity. `unlinked` lists remaining
eligible unmatched IDs. `confirmed` contains one list of live IDs per human
decision. `needs_review` contains ambiguous IDs. Both sets are excluded
from automatic suggestions. A similarity score is not a probability. Treat each suggestion
as a candidate for [human review](voice-review.md). Never use it for authentication.

## Decision rule

1. Select completed profiles with a current grant, an unexpired profile
   lifetime and the exact TitaNet revision and preprocessing version.
   Both the source and the grant must belong to the requested library.
   Validate and normalize all 192-dimensional vectors before comparison.
2. Compare every pair from different recordings. Connect pairs with cosine
   similarity **at least 0.92**. The threshold is specific to this model.
   Participant IDs and local speaker numbers never link separate recordings.
3. Suggest a connected group only when every cross-recording pair passes
   the threshold. Within one recording all members of a group must share
   one slot and grant. If A matches B and B matches C but A fails to match
   C across recordings, keep the entire ambiguous set unlinked.

Suggestions are recomputed on demand. A pass rechecks eligible IDs every
65,536 pairs and before returning. If membership changes, discard the pass
and rerun the command. Withdrawal and expiry remove profiles from subsequent
results. No persistent group index or extra copy of the vectors is created.
Protect and discard exported results separately. An eligible profile can
outlive playback permission. Always recheck the source before playing a clip.

The exact search performs a quadratic number of pair checks and keeps
linear working storage. It targets small local libraries. Large-library
latency and retrieval optimizations have not been evaluated.

## Calibration and held-out results

This is a synthetic regression benchmark on macOS 27.2.1 with TitaNet Large
and the [pinned Python environment](embeddings.md). Each session is a newly
synthesized clip. A label is one macOS voice in one locale. Each label has
three different prompts at 165, 180 and 155 words per minute. The calibration
and evaluation sets use different voices and prompts.

- Calibration used Eddy, Flo, Grandma and Grandpa in each locale. All 24
  clips passed the quality gate. The largest different-label cosine was
  0.9163. To prioritize avoiding false merges, choose the first hundredth
  strictly above that maximum. At 0.92, the final groups incorrectly linked
  0 of 252 different-label pairs and missed 16 of 24 same-label pairs.
- The held-out set used Reed, Rocko, Sandy and Shelley in each locale,
  plus Yuna in Korean and Samantha in English. All 30 clips passed.
  Six groups covered 15 profiles. The remaining 15 stayed unlinked.

Count an unordered pair as a false merge when different labels appear
in one suggested group. Count a false split whenever equal labels do not
appear together, including abstentions. Score the final groups after
ambiguity checks.

| Held-out pairs | False merges / different | False splits / same |
| --- | ---: | ---: |
| Korean | 0 / 90 | 8 / 15 |
| English | 0 / 90 | 10 / 15 |
| Between locales | 0 / 225 | No same-label pairs |
| All | 0 / 405 (0%) | 18 / 30 (60%) |

The high missed-pair rate limits recall. These clips do not measure real
speaker accuracy, microphone noise, diarization errors or a bilingual person
switching languages. Validate on separately consented human sessions before
relying on the threshold in deployment. Keep reviewed names and corrections
separate from these suggestions.

## Reproduce

Install the macOS voices above and use the local weights and interpreter
from the embedding guide. Run from the repository root.

```sh
export VOICE_PYTHON="$WORK/voice/bin/python"
export VOICE_MODEL="$WORK/titanet.onnx"
cargo test --locked -p omni-storage multilingual_sessions -- --ignored --nocapture
```

The optional test uses `say` and `afconvert` in a temporary directory.
It pipes synthetic vectors directly to the Rust grouping implementation and
reports aggregate counts. No microphone is opened. Voice assets can vary by
OS release. The test stops if calibration no longer reproduces the pinned
threshold. The [aggregate report](../benchmarks/voice/results.json) records
the measured model and counts.
