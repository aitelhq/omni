"""Read timestamped results from a local trusted NeMo-Speech.cpp bridge."""

import ctypes as c
import os


def decode(bridge, model, language, chunks):
    lib = c.CDLL(os.fspath(bridge))
    ptr, size = c.c_void_p, c.c_size_t

    def bind(name, result, *args):
        prefix = "" if name.startswith("omni_") else "nemo_speech_asr_result_"
        fn = getattr(lib, prefix + name)
        fn.restype, fn.argtypes = result, args
        return fn

    create = bind("omni_open", ptr, c.c_char_p, c.c_char_p)
    close = bind("omni_close", None, ptr)
    push = bind("omni_push", c.c_int, ptr, ptr, size)
    pull = bind("omni_next", c.c_int, ptr, c.POINTER(ptr))
    release = bind("destroy", None, ptr)
    final = bind("is_final", c.c_bool, ptr)
    seconds = bind("audio_processed", c.c_float, ptr)
    text = bind("transcript", c.c_char_p, ptr, size)
    count = bind("word_count", size, ptr, size)
    word = bind("word_text", c.c_char_p, ptr, size, size)
    start = bind("word_start_time", c.c_int32, ptr, size, size)
    end = bind("word_end_time", c.c_int32, ptr, size, size)
    decoder = create(os.fsencode(model), language.encode())
    if not decoder:
        raise RuntimeError("Cannot initialize ASR")

    def drain():
        while True:
            r = ptr()
            if pull(decoder, c.byref(r)):
                raise RuntimeError("ASR read failed")
            if not r:
                return
            try:
                words = [
                    (start(r, 0, i), end(r, 0, i), word(r, 0, i).decode())
                    for i in range(count(r, 0))
                ]
                yield (
                    final(r),
                    round(seconds(r) * 16000),
                    (text(r, 0) or b"").decode(),
                    words,
                )
            finally:
                release(r)

    try:
        for block in chunks:
            if len(block) and push(decoder, block.ctypes.data, len(block)):
                raise RuntimeError("ASR push failed")
            yield from drain()
        if push(decoder, None, 0):
            raise RuntimeError("ASR flush failed")
        yield from drain()
    finally:
        close(decoder)
