#!/bin/bash
# Run on Apple Silicon with trusted local models. Keep data out of the source tree.
set -euo pipefail
cd "$(dirname "$0")"
: "${DATA:?absolute scratch directory required}"
: "${NEMO:?absolute NeMo-Speech.cpp source directory required}"
: "${KANA:?absolute Kanana snapshot directory named kana required}"
: "${GGUF:?absolute Nemotron model file required}"
umask 077
mkdir -p "$DATA"
python - "$KANA/model.safetensors" "$GGUF" <<'PYTHON'
import hashlib
import sys

for path, digest in zip(sys.argv[1:], (
    "630f45e20fdcbcb994254f50e82f2997303c2f953f9d82127760a8f8c9d79a1d",
    "3fc991d3badad7277c11030a7519832cddaf2057aafed6d4b25147e953a070b1",
), strict=True):
    with open(path, "rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != digest:
            raise SystemExit(f"Unexpected weights in {path}")
PYTHON
python fixtures.py "$DATA"
B="$NEMO/build/metal-asr/bin"
export NEMO_BRIDGE="$DATA/bridge.dylib"
clang -Wall -Werror -dynamiclib -I"$NEMO/include" bridge.c -L"$B" \
  -lnemo_speech_asr_c -Wl,-rpath,"$B" -o "$NEMO_BRIDGE"
python replay.py kanana "$DATA" "$KANA" > "$DATA/kanana.jsonl"
python replay.py nemotron "$DATA" "$GGUF" > "$DATA/nemotron.jsonl"
python replay.py nemotron "$DATA" "$GGUF" --switch > "$DATA/nemotron-switch.jsonl"
python replay.py kanana "$DATA" "$KANA" --switch > "$DATA/kanana-switch.jsonl"
python score.py "$DATA/manifest.json" "$DATA/kanana.jsonl" "$DATA/nemotron.jsonl" \
  "$DATA/kanana-switch.jsonl" "$DATA/nemotron-switch.jsonl" > "$DATA/report.json"
echo "Report saved to $DATA/report.json"
