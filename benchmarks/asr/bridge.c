// Thin C ABI bridge to keep version-dependent config layouts out of Python.
#include <nemo_speech/asr.h>

int open_model(const char *path, nemo_speech_asr_recognizer **out) {
    nemo_speech_asr_backend_config backend = {.size = sizeof(backend), .gpu = 0};
    nemo_speech_asr_model_config model = {.size = sizeof(model), .path = path};
    nemo_speech_asr_streaming_config streaming = {
        .size = sizeof(streaming), .chunk_size = 0.16f,
        .ctc_left_padding = 1.92f, .ctc_right_padding = 1.92f, .rnnt_right_context = 1};
    nemo_speech_asr_recognizer_config config = {
        .size = sizeof(config), .model = &model, .backend = &backend, .streaming = &streaming};
    return nemo_speech_asr_create(&config, out);
}

int open_stream(nemo_speech_asr_recognizer *model, const char *language,
                nemo_speech_asr_stream **out) {
    nemo_speech_asr_recognition_options options = nemo_speech_asr_recognition_options_default();
    options.language_code = language;
    options.interim_results = true;
    return nemo_speech_asr_streaming_recognize(model, &options, out);
}
