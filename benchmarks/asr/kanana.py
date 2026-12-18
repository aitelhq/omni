"""Single-stream MPS adapter for the pinned Kanana 2 O snapshot."""

import ast
import hashlib
import sys

import numpy as np
import torch
import torch.nn.functional as F


def encoder_type(root):
    # Load just the upstream streaming encoder without importing its CUDA/vLLM server.
    from kana.modeling_audio import FRAMES_PER_TOKEN, _FRONTEND_HALO_FRAMES

    path = root / "vllm/src/kanana2_o_vllm/strm.py"
    source = path.read_bytes()
    if (
        hashlib.sha256(source).hexdigest()
        != "bf54d36746fb4ed8a112a13ff41638333394db0c5081688c062424887f5adbdd"
    ):
        raise ValueError("Unexpected Kanana streaming encoder")
    tree = ast.parse(source)
    tree.body = [
        n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "StrmEncoder"
    ]
    scope = dict(
        torch=torch,
        F=F,
        STREAM_ENCODER_BLOCK=1,
        FRAMES_PER_TOKEN=FRAMES_PER_TOKEN,
        _FRONTEND_HALO_FRAMES=_FRONTEND_HALO_FRAMES,
    )
    exec(compile(tree, str(path), "exec"), scope)
    return scope["StrmEncoder"]


def load(root):
    if root.name != "kana":
        raise ValueError("Place the trusted snapshot in a directory named kana")
    sys.path.insert(0, str(root.parent))
    from kana.modeling import Kanana2OForConditionalGeneration
    from kana.processing import (
        Kanana2OProcessor,
        AUDIO_PLACEHOLDER,
        AUDIO_START_TOKEN,
        AUDIO_END_TOKEN,
    )

    model = (
        Kanana2OForConditionalGeneration.from_pretrained(str(root), dtype=torch.float16)
        .eval()
        .to("mps")
    )
    processor = Kanana2OProcessor.from_pretrained(str(root))
    encoder = encoder_type(root)
    stops = [128040, 128010]

    class Context:
        device = "mps"
        tower = model.model.audio_tower.float()

    Context.processor = processor

    @torch.inference_mode()
    def decode(audio, group, pace, observe):
        prompt = (
            "Transcribe the speech in real time."
            if group == "en"
            else "들리는 대로 실시간으로 받아쓰세요."
        )
        if group == "switch":
            prompt = "한국어와 영어를 번역하지 말고 들리는 대로 원래 언어로 실시간으로 받아쓰세요."
        messages = [
            dict(
                role="user",
                content=[dict(type="audio"), dict(type="text", text=prompt)],
            )
        ]
        template = processor.apply_chat_template(
            messages, tokenize=False, add_generation_prompt=True
        )
        template = template.replace(
            AUDIO_PLACEHOLDER, AUDIO_START_TOKEN + AUDIO_END_TOKEN
        )
        ids = processor.tokenizer.encode(template, add_special_tokens=False)
        tokens = []
        cache = None
        encode = encoder(Context)
        waveform = np.pad(audio, (0, 16000))
        embed = model.get_input_embeddings()
        for end in range(7680, len(waveform) + 7680, 7680):
            pace(end)
            rows = encode(waveform[:end])
            inputs = embed(torch.tensor([ids], device="mps"))
            inputs = torch.cat([inputs, rows[None].to(inputs.dtype)], dim=1)
            for _ in range(40):
                offset = cache.get_seq_length() if cache is not None else 0
                positions = torch.arange(offset, offset + inputs.size(1), device="mps")
                hidden, cache = model.model.language_model(
                    inputs,
                    positions[None, None].expand(3, 1, -1),
                    past_key_values=cache,
                    use_cache=True,
                )
                logits = model.lm_head(hidden[:, -1])[0].float()
                token = logits.argmax().item()
                if token in stops and logits.softmax(-1)[token].item() < 0.5:
                    logits[stops] = -torch.inf
                    token = logits.argmax().item()
                ids = [token]
                if token in stops:
                    break
                tokens.append(token)
                observe(processor.tokenizer.decode(tokens, skip_special_tokens=True))
                inputs = embed(torch.tensor([ids], device="mps"))
        return processor.tokenizer.decode(tokens, skip_special_tokens=True)

    return decode
