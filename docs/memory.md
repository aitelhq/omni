# Local memory

Use a [timeline session](timeline.md). POST to
`/api/recordings/{id}/summary` with the session bearer. The local Rust
worker ranks exact sentences from retained final transcripts by average
term frequency, deduplicates them and returns up to five in source order.
Each claim includes the recording, job and half-open frame interval.
A missing usable passage produces an empty list with `uncertain: true`.
This extractive baseline does not infer facts or validate ASR accuracy.

The encrypted vault records excerpts and the algorithm revision alongside
the source artifact. A later completed pass for the same range invalidates
older excerpts. Every request recomputes the selection from live sources.
Removing a recording or sweeping expired text cascades to its excerpts.

## Semantic retrieval

Install the optional trusted local CPU runtime on the timeline host.
Provision the pinned [E5 files](https://huggingface.co/Xenova/multilingual-e5-small/tree/761b726dd34fb83930e26aab4e9ac3899aa1fa78)
before disconnecting. Place `tokenizer.json` and `onnx/model_quantized.onnx`
(renamed to `model.onnx`) side by side. The worker checks both SHA-256
digests before decoding any text. The repository contains no weights.

```sh
python3.12 -m venv /private/e5
/private/e5/bin/pip install -r deploy/memory/requirements.txt
export OMNI_MEMORY_PYTHON=/private/e5/bin/python
export OMNI_MEMORY_MODEL=/private/e5/weights
"$OMNI_MEMORY_PYTHON" -B deploy/memory/evaluate.py "$OMNI_MEMORY_MODEL"
omni timeline
```

POST `{"query":"도서관"}` to `/api/retrieve` with a timeline session.
Each request encodes up to 256 missing passages and ranks the indexed
subset by cosine similarity. Repeat for larger libraries. Results include
up to ten source ranges. The 384-dimensional text index is separate from
voice profiles. The encoder truncates at 512 tokens and mean pools the
unpadded sequence. Results can miss evidence and scores are not probabilities.
Only active sources from the current library are submitted. The server
rechecks the session and live sources after inference.

The included three-passage synthetic check returned top-1 hits for 3/3
Korean, 3/3 English, 3/3 Korean-to-English and 3/3 English-to-Korean
queries on the development Mac. This small check cannot establish
accuracy on real conversations.

## Ask and inspect sources

In the timeline, choose **Summarize recording** or enter a question under
**Local memory**. POST `{"query":"Where is the meeting?"}` to `/api/ask`
for the same extractive answer. Each button opens the corresponding source
range. The client rechecks citations against active revisions.

The answer policy keeps statements with cosine similarity of at least
0.78 and matching content terms, and excludes questions. It shows up to
five distinct excerpts side by side, including competing accounts. No
excerpt means insufficient evidence. The score floor is a heuristic.
Lexical checks can reject cross-language evidence, miss negation or admit
irrelevant passages. Inspect the original recording before relying on a claim.
