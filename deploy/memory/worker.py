"""Offline multilingual E5 encoder. Read one JSON request from stdin."""
import hashlib
import json
from pathlib import Path
import sys

import numpy as np
import onnxruntime as ort
from tokenizers import Tokenizer


def checked(root, name, expected):
    data = (root / name).read_bytes()
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError("model mismatch")
    return data


class Encoder:
    def __init__(self, root):
        self.tokenizer = Tokenizer.from_str(checked(
            root, "tokenizer.json",
            "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39",
        ).decode())
        self.tokenizer.enable_truncation(max_length=512)
        self.model = ort.InferenceSession(checked(
            root, "model.onnx",
            "f80102d3f2a1229f387d3c81909990d8945513e347b0eab049f7de3c6f98c193",
        ), providers=["CPUExecutionProvider"])

    def encode(self, text, query=False):
        prefix = "query: " if query else "passage: "
        ids = np.asarray([self.tokenizer.encode(prefix + text).ids], dtype=np.int64)
        # One unpadded sequence per call.
        hidden = self.model.run(None, {
            "input_ids": ids, "attention_mask": np.ones_like(ids),
            "token_type_ids": np.zeros_like(ids),
        })[0]
        pooled = hidden[0].mean(axis=0)
        return pooled / np.linalg.norm(pooled)


if __name__ == "__main__":
    encoder = Encoder(Path(sys.argv[1]))
    texts = json.load(sys.stdin)
    vectors = [encoder.encode(text, i == 0).tolist() for i, text in enumerate(texts)]
    json.dump(vectors, sys.stdout, allow_nan=False)
