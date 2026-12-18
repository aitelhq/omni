"""One standalone Sortformer stream. No transcript, reference speaker or enrollment."""

import ctypes as c
from contextlib import contextmanager
import os


class Config(c.Structure):
    _fields_ = [
        ("size", c.c_size_t),
        ("model_path", c.c_char_p),
        ("gpu", c.c_int32),
        ("preset", c.c_char_p),
        ("chunk", c.c_int32),
        ("right", c.c_int32),
        ("left", c.c_int32),
        ("fifo", c.c_int32),
        ("cache", c.c_int32),
        ("period", c.c_int32),
    ]


class Thresholds(c.Structure):
    _fields_ = [
        ("size", c.c_size_t),
        ("onset", c.c_float),
        ("offset", c.c_float),
        ("pad_start", c.c_double),
        ("pad_end", c.c_double),
        ("gap", c.c_double),
        ("duration", c.c_double),
    ]


class Segment(c.Structure):
    _fields_ = [("start", c.c_double), ("end", c.c_double), ("speaker", c.c_int32)]


@contextmanager
def stream(library, weights, *, baseline=False):
    lib = c.CDLL(os.fspath(library))
    ptr, size = c.c_void_p, c.c_size_t

    def bind(name, *args, result=c.c_int):
        fn = getattr(lib, "nemo_speech_diar_" + name)
        fn.restype, fn.argtypes = result, args
        return fn

    def check(status):
        if status:
            raise RuntimeError("Diarization failed")

    create = bind("create", c.POINTER(Config), c.POINTER(ptr))
    destroy = bind("destroy", ptr, result=None)
    start = bind("stream_open", ptr, c.POINTER(ptr))
    push = bind("stream_push_f32", ptr, ptr, size, c.c_int32)
    finish = bind("stream_finish", ptr)
    close = bind("stream_close", ptr, result=None)
    segments = bind("segments", ptr, ptr, c.POINTER(Segment), size, c.POINTER(size))
    cfg = Config(c.sizeof(Config), os.fsencode(weights), 0, b"v3-streaming")
    thresholds = Thresholds(c.sizeof(Thresholds), 0.4, 0.3, 0.1, 0.1, 0.15, 0.12)
    config = None if baseline else c.byref(thresholds)
    model, handle = ptr(), ptr()

    def update(block):
        if block is None:
            check(finish(handle))
        else:
            check(push(handle, block.ctypes.data, len(block), 16000))
        n = size()
        check(segments(handle, config, None, 0, c.byref(n)))
        items = (Segment * n.value)()
        if n.value:
            check(segments(handle, config, items, n.value, c.byref(n)))
        return [(s.start, s.end, s.speaker) for s in items]

    check(create(c.byref(cfg), c.byref(model)))
    try:
        check(start(model, c.byref(handle)))
        yield update
    finally:
        if handle:
            close(handle)
        destroy(model)
