/*
 * third_party/nexora_audio.c — тонкие обёртки над miniaudio для NexoraAudio.
 *
 * Собирается build.rs (gcc). Rust видит только непрозрачные указатели и
 * POD-значения, поэтому внутренние структуры miniaudio не дублируются в Rust.
 *
 * Лицензия miniaudio: public domain / Unlicense (см. third_party/miniaudio/LICENSE).
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>

/*
 * stb_vorbis (public domain, v1.25) подключается ДО miniaudio: miniaudio
 * включает свой Vorbis-декодер только если видит include-guard stb_vorbis
 * (STB_VORBIS_INCLUDE_STB_VORBIS_H). Декодеры WAV/FLAC/MP3 встроены в сам
 * miniaudio.
 */
#include "miniaudio/stb_vorbis.c"

#define MINIAUDIO_IMPLEMENTATION
/* Отключаем неиспользуемые подсистемы: кодеки (декодирование) и устройство
 * оставляем. Генерация сигналов, ресурс-менеджер, граф узлов и движок не нужны. */
#define MA_NO_ENCODING
#define MA_NO_GENERATION
#define MA_NO_RESOURCE_MANAGER
#define MA_NO_NODE_GRAPH
#define MA_NO_ENGINE
#include "miniaudio.h"

/* ============================ Декодер ============================ */

int na_dec_open(const char* path, void** out, char* err, size_t errlen)
{
    ma_decoder* d;
    ma_decoder_config cfg;
    ma_result r;

    *out = NULL;
    d = (ma_decoder*)calloc(1, sizeof(ma_decoder));
    if (!d) {
        snprintf(err, errlen, "out of memory");
        return (int)MA_OUT_OF_MEMORY;
    }

    /* f32, каналы и частота источника — конвертация делается в Rust. */
    cfg = ma_decoder_config_init(ma_format_f32, 0, 0);
    r = ma_decoder_init_file(path, &cfg, d);
    if (r != MA_SUCCESS) {
        snprintf(err, errlen, "%s", ma_result_description(r));
        free(d);
        return (int)r;
    }
    *out = d;
    return 0;
}

uint32_t na_dec_channels(void* d)
{
    /* Конфиг инициализации: каналы источника (0 = оставить как есть). */
    return ((ma_decoder*)d)->outputChannels;
}

uint32_t na_dec_samplerate(void* d)
{
    /* Конфиг инициализации: частота источника (0 = оставить как есть). */
    return ((ma_decoder*)d)->outputSampleRate;
}

/* Длина в кадрах; если формат не сообщает длину (некоторые Vorbis-потоки),
 * возвращает >0 с *out == 0 — тогда длина становится известна после чтения. */
int na_dec_length(void* d, uint64_t* out)
{
    ma_uint64 len = 0;
    ma_result r = ma_decoder_get_length_in_pcm_frames((ma_decoder*)d, &len);
    *out = (uint64_t)len;
    if (r != MA_SUCCESS) {
        *out = 0;
        return (int)r;
    }
    return 0;
}

/* Читает до `frames` кадров во float32 (interleaved). Возвращает 0 при успехе,
 * код ma_result при ошибке; прочитанное число кадров — в *read (0 = конец). */
int na_dec_read(void* d, float* out, uint64_t frames, uint64_t* read)
{
    ma_uint64 n = 0;
    ma_result r = ma_decoder_read_pcm_frames((ma_decoder*)d, out, frames, &n);
    *read = (uint64_t)n;
    if (r != MA_SUCCESS && r != MA_AT_END) {
        return (int)r;
    }
    return 0;
}

int na_dec_seek(void* d, uint64_t frame)
{
    return (int)ma_decoder_seek_to_pcm_frame((ma_decoder*)d, frame);
}

void na_dec_close(void* d)
{
    if (d) {
        ma_decoder_uninit((ma_decoder*)d);
        free(d);
    }
}

/* ============================ Устройство ============================ */

typedef void (*na_device_cb)(void* userdata, float* out, uint32_t frames);

typedef struct na_device {
    ma_context ctx;
    ma_device dev;
    na_device_cb cb;
    void* userdata;
    uint32_t rate;
} na_device;

static void na_device_data_callback(ma_device* pDevice, void* pOutput,
                                    const void* pInput, ma_uint32 frameCount)
{
    na_device* nd = (na_device*)pDevice->pUserData;
    (void)pInput;
    /* Сначала тишина: если Rust-сторона не готова, будет гарантированная тишина. */
    memset(pOutput, 0, (size_t)frameCount * pDevice->playback.channels * sizeof(float));
    if (nd && nd->cb) {
        nd->cb(nd->userdata, (float*)pOutput, frameCount);
    }
}

/* Открывает устройство воспроизведения (f32). Только реальные бэкенды:
 * PulseAudio → ALSA → JACK; null-бэкенд исключён намеренно, чтобы не
 * «играть» беззвучно. Возвращает NULL при ошибке (текст в err). */
na_device* na_dev_open(uint32_t rate, uint32_t channels, na_device_cb cb,
                       void* userdata, char* err, size_t errlen)
{
    static const ma_backend backends[] = {
        ma_backend_pulseaudio,
        ma_backend_alsa,
        ma_backend_jack,
    };
    na_device* nd;
    ma_device_config cfg;
    ma_result r;

    nd = (na_device*)calloc(1, sizeof(na_device));
    if (!nd) {
        snprintf(err, errlen, "out of memory");
        return NULL;
    }
    nd->cb = cb;
    nd->userdata = userdata;

    r = ma_context_init(backends, sizeof(backends) / sizeof(backends[0]), NULL, &nd->ctx);
    if (r != MA_SUCCESS) {
        snprintf(err, errlen, "%s", ma_result_description(r));
        free(nd);
        return NULL;
    }

    cfg = ma_device_config_init(ma_device_type_playback);
    cfg.playback.format = ma_format_f32;
    cfg.playback.channels = channels;
    cfg.sampleRate = rate;
    cfg.periodSizeInFrames = 512;
    cfg.dataCallback = na_device_data_callback;
    cfg.pUserData = nd;

    r = ma_device_init(&nd->ctx, &cfg, &nd->dev);
    if (r != MA_SUCCESS) {
        ma_context_uninit(&nd->ctx);
        snprintf(err, errlen, "%s", ma_result_description(r));
        free(nd);
        return NULL;
    }

    nd->rate = nd->dev.sampleRate;
    return nd;
}

int na_dev_start(na_device* nd)
{
    ma_result r = ma_device_start(&nd->dev);
    return r == MA_SUCCESS ? 0 : (int)r;
}

int na_dev_stop(na_device* nd)
{
    ma_result r = ma_device_stop(&nd->dev);
    return r == MA_SUCCESS ? 0 : (int)r;
}

void na_dev_close(na_device* nd)
{
    if (!nd) {
        return;
    }
    ma_device_uninit(&nd->dev);
    ma_context_uninit(&nd->ctx);
    free(nd);
}

uint32_t na_dev_rate(const na_device* nd)
{
    return nd->rate;
}

/* Идентификатор активного бэкенда (ma_backend) для строки состояния. */
int na_dev_backend(const na_device* nd)
{
    return (int)nd->ctx.backend;
}

const char* na_backend_label(int backend)
{
    switch (backend) {
    case ma_backend_pulseaudio: return "PulseAudio";
    case ma_backend_alsa:       return "ALSA";
    case ma_backend_jack:       return "JACK";
    default:                    return "";
    }
}
