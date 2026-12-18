"""Push real-time chunks through the NeMo-Speech.cpp C ABI."""

import atexit
import ctypes as c
import os


def load(path):
    lib = c.CDLL(os.environ["NEMO_BRIDGE"])
    ptr = c.c_void_p

    def bind(name, result, *args):
        fn = getattr(
            lib, name if name.startswith("open_") else "nemo_speech_asr_" + name
        )
        fn.restype, fn.argtypes = result, args
        return fn

    error = bind("last_error", c.c_char_p)
    create = bind("open_model", c.c_int, c.c_char_p, c.POINTER(ptr))
    start = bind("open_stream", c.c_int, ptr, c.c_char_p, c.POINTER(ptr))
    push = bind("stream_push_f32", c.c_int, ptr, ptr, c.c_size_t, c.c_int)
    finish = bind("stream_finish", c.c_int, ptr)
    pull = bind("stream_next", c.c_int, ptr, c.POINTER(ptr))
    transcript = bind("result_transcript", c.c_char_p, ptr, c.c_size_t)
    final = bind("result_is_final", c.c_bool, ptr)
    release = bind("result_destroy", None, ptr)
    close = bind("stream_close", None, ptr)

    def check(status):
        if status:
            raise RuntimeError(error())

    model = ptr()
    check(create(os.fsencode(path), c.byref(model)))
    atexit.register(bind("destroy", None, ptr), model)

    def decode(audio, group, pace, observe):
        stream = ptr()
        language = {"en": b"en-US", "switch": b"auto"}.get(group, b"ko-KR")
        check(start(model, language, c.byref(stream)))
        segments = []

        def drain():
            while True:
                result = ptr()
                check(pull(stream, c.byref(result)))
                if not result:
                    return
                try:
                    text = (transcript(result, 0) or b"").decode()
                    observe(text)
                    if final(result):
                        segments.append(text)
                finally:
                    release(result)

        try:
            for offset in range(0, len(audio), 1600):
                block = audio[offset : offset + 1600]
                pace(offset + len(block))
                check(push(stream, block.ctypes.data, len(block), 16000))
                drain()
            check(finish(stream))
            drain()
            return " ".join(segments)
        finally:
            close(stream)

    return decode
