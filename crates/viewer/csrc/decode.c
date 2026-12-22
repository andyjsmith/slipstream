// H.264 decoding with FFmpeg, on the GPU where one of its ways to do that works.
#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext.h>
#include <libavutil/pixdesc.h>
#include <stdlib.h>

struct slip_decoder {
    AVCodecContext *ctx;
    AVBufferRef *device;
    enum AVPixelFormat hw;
    AVPacket *packet;
    AVFrame *frame, *copy;
};

// A decoded picture in ordinary memory: brightness, then colour interleaved (nv12) or as two planes.
struct slip_picture {
    const uint8_t *plane[3];
    int stride[3];
    int width, height, nv12;
};

void slip_decoder_free(struct slip_decoder *d) {
    if (!d) return;
    avcodec_free_context(&d->ctx);
    av_buffer_unref(&d->device);
    av_packet_free(&d->packet);
    av_frame_free(&d->frame);
    av_frame_free(&d->copy);
    free(d);
}

static enum AVPixelFormat pick(AVCodecContext *ctx, const enum AVPixelFormat *offered) {
    struct slip_decoder *d = ctx->opaque;
    for (const enum AVPixelFormat *f = offered; *f != AV_PIX_FMT_NONE; f++)
        if (*f == d->hw) return *f;
    // The GPU cannot do this stream after all. The first plain format is the CPU's.
    for (const enum AVPixelFormat *f = offered; *f != AV_PIX_FMT_NONE; f++)
        if (!(av_pix_fmt_desc_get(*f)->flags & AV_PIX_FMT_FLAG_HWACCEL)) return *f;
    return AV_PIX_FMT_NONE;
}

struct slip_decoder *slip_decoder_new(int gpu, const char **how) {
    av_log_set_level(AV_LOG_FATAL);
    const AVCodec *codec = avcodec_find_decoder(AV_CODEC_ID_H264);
    struct slip_decoder *d = calloc(1, sizeof *d);
    if (!codec || !d) return free(d), NULL;
    d->hw = AV_PIX_FMT_NONE;
    d->ctx = avcodec_alloc_context3(codec);
    d->packet = av_packet_alloc();
    d->frame = av_frame_alloc();
    d->copy = av_frame_alloc();
    if (!d->ctx || !d->packet || !d->frame || !d->copy) return slip_decoder_free(d), NULL;
    *how = NULL;
    static const enum AVHWDeviceType kinds[] = {
        AV_HWDEVICE_TYPE_VIDEOTOOLBOX, AV_HWDEVICE_TYPE_VAAPI, AV_HWDEVICE_TYPE_CUDA, AV_HWDEVICE_TYPE_VDPAU,
    };
    for (size_t k = 0; gpu && !d->device && k < sizeof kinds / sizeof *kinds; k++) {
        for (int i = 0;; i++) {
            const AVCodecHWConfig *c = avcodec_get_hw_config(codec, i);
            if (!c) break;
            if (c->device_type != kinds[k] || !(c->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX)) continue;
            if (av_hwdevice_ctx_create(&d->device, kinds[k], NULL, NULL, 0) == 0) {
                d->hw = c->pix_fmt;
                *how = av_hwdevice_get_type_name(kinds[k]);
            }
            break;
        }
    }
    d->ctx->opaque = d;
    d->ctx->get_format = pick;
    d->ctx->hw_device_ctx = d->device ? av_buffer_ref(d->device) : NULL;
    // Whole pictures in, whole pictures out: threads that work on several pictures at once would hold some back.
    d->ctx->flags |= AV_CODEC_FLAG_LOW_DELAY;
    d->ctx->flags2 |= AV_CODEC_FLAG2_FAST;
    d->ctx->thread_type = FF_THREAD_SLICE;
    d->ctx->thread_count = d->device ? 1 : 4;
    if (avcodec_open2(d->ctx, codec, NULL) < 0) return slip_decoder_free(d), NULL;
    return d;
}

// 1 with a picture, which stays valid until the next call; 0 if none came out; negative on errors.
// `data` needs AV_INPUT_BUFFER_PADDING_SIZE zero bytes behind it.
int slip_decode(struct slip_decoder *d, const uint8_t *data, int len, struct slip_picture *out) {
    d->packet->data = (uint8_t *)data;
    d->packet->size = len;
    int r = avcodec_send_packet(d->ctx, d->packet);
    if (r < 0) return r;
    int got = 0;
    AVFrame *f = d->frame;
    // Usually exactly one. Only the newest is worth showing.
    while ((r = avcodec_receive_frame(d->ctx, d->copy)) == 0) {
        av_frame_unref(f);
        av_frame_move_ref(f, d->copy);
        got = 1;
    }
    if (r != AVERROR(EAGAIN) && r != AVERROR_EOF) return r;
    if (!got) return 0;
    if (f->format == d->hw && d->hw != AV_PIX_FMT_NONE) {
        if ((r = av_hwframe_transfer_data(d->copy, f, 0)) < 0) return r;
        d->copy->width = f->width;
        d->copy->height = f->height;
        av_frame_unref(f);
        av_frame_move_ref(f, d->copy);
    }
    switch (f->format) {
    case AV_PIX_FMT_NV12: out->nv12 = 1; break;
    case AV_PIX_FMT_YUV420P: case AV_PIX_FMT_YUVJ420P: out->nv12 = 0; break;
    default: return AVERROR(ENOSYS);
    }
    for (int i = 0; i < 3; i++) {
        out->plane[i] = f->data[i];
        out->stride[i] = f->linesize[i];
        if (i < 3 - out->nv12 && (!f->data[i] || f->linesize[i] <= 0)) return AVERROR(EINVAL);
    }
    out->width = f->width;
    out->height = f->height;
    return 1;
}
