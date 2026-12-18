// Pinned NeMo-Speech.cpp ABI. One stream owns one contiguous source interval.
#include <nemo_speech/asr.h>
#include <stdlib.h>

typedef struct {
    nemo_speech_asr_recognizer *model;
    nemo_speech_asr_stream *stream;
} decoder;

void omni_close(decoder *d) {
    if (d->stream) nemo_speech_asr_stream_close(d->stream);
    if (d->model) nemo_speech_asr_destroy(d->model);
    free(d);
}

decoder *omni_open(const char *path, const char *language) {
    decoder *d = calloc(1, sizeof(*d));
    if (!d) return NULL;
    nemo_speech_asr_backend_config backend = {.size = sizeof(backend), .gpu = 0};
    nemo_speech_asr_model_config model = {.size = sizeof(model), .path = path};
    nemo_speech_asr_streaming_config streaming = {
        .size = sizeof(streaming), .chunk_size = 0.16f,
        .ctc_left_padding = 1.92f, .ctc_right_padding = 1.92f, .rnnt_right_context = 1};
    nemo_speech_asr_recognizer_config config = {
        .size = sizeof(config), .model = &model, .backend = &backend, .streaming = &streaming};
    nemo_speech_asr_recognition_options opts = nemo_speech_asr_recognition_options_default();
    opts.language_code = language;
    opts.interim_results = true;
    opts.enable_word_time_offsets = true;
    if (nemo_speech_asr_create(&config, &d->model) ||
        nemo_speech_asr_streaming_recognize(d->model, &opts, &d->stream)) {
        omni_close(d);
        return NULL;
    }
    return d;
}

int omni_push(decoder *d, const float *audio, size_t frames) {
    if (!audio) return nemo_speech_asr_stream_finish(d->stream);
    return nemo_speech_asr_stream_push_f32(d->stream, audio, frames, 16000);
}

int omni_next(decoder *d, nemo_speech_asr_result **out) {
    return nemo_speech_asr_stream_next(d->stream, out);
}
