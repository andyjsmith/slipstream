#include "slip.h"
#include <pipewire/pipewire.h>
#include <spa/param/audio/format-utils.h>

struct audio {
	struct pw_main_loop *loop;
	struct pw_stream *stream;
	void (*samples)(void *, const int16_t *, int32_t);
	void *user;
	int failed;
};

static void on_process(void *user)
{
	struct audio *a = user;
	struct pw_buffer *b;
	while ((b = pw_stream_dequeue_buffer(a->stream))) {
		struct spa_data *d = &b->buffer->datas[0];
		uint32_t off = SPA_MIN(d->chunk->offset, d->maxsize);
		uint32_t len = SPA_MIN(d->chunk->size, d->maxsize - off);
		if (d->data && len >= 4)
			a->samples(a->user, SPA_PTROFF(d->data, off, const int16_t), len / 4);
		pw_stream_queue_buffer(a->stream, b);
	}
}

static void on_state(void *user, enum pw_stream_state old, enum pw_stream_state state, const char *error)
{
	struct audio *a = user;
	if (state == PW_STREAM_STATE_ERROR || (state == PW_STREAM_STATE_UNCONNECTED && old != PW_STREAM_STATE_CONNECTING)) {
		a->failed = 1;
		pw_main_loop_quit(a->loop);
	}
}

static const struct pw_stream_events events = {
	PW_VERSION_STREAM_EVENTS,
	.state_changed = on_state,
	.process = on_process,
};

int slip_audio_run(void (*samples)(void *, const int16_t *, int32_t), void *user)
{
	pw_init(NULL, NULL);
	struct audio a = { .samples = samples, .user = user, .failed = 1 };
	if (!(a.loop = pw_main_loop_new(NULL)))
		return -1;
	/* A stream of class Audio/Sink shows up as a sound card of its own, and programs play into it. */
	a.stream = pw_stream_new_simple(pw_main_loop_get_loop(a.loop), "slip-audio", pw_properties_new(
		PW_KEY_MEDIA_TYPE, "Audio", PW_KEY_MEDIA_CATEGORY, "Capture", PW_KEY_MEDIA_CLASS, "Audio/Sink",
		PW_KEY_NODE_NAME, "slip-audio", PW_KEY_NODE_DESCRIPTION, "Slipstream",
		PW_KEY_NODE_LATENCY, "240/48000", PW_KEY_NODE_VIRTUAL, "true", PW_KEY_PRIORITY_SESSION, "3000", NULL), &events, &a);
	if (a.stream) {
		uint8_t buf[1024];
		struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, sizeof(buf));
		const struct spa_pod *p = spa_format_audio_raw_build(&b, SPA_PARAM_EnumFormat,
			&SPA_AUDIO_INFO_RAW_INIT(.format = SPA_AUDIO_FORMAT_S16_LE, .rate = 48000, .channels = 2,
				.position = { SPA_AUDIO_CHANNEL_FL, SPA_AUDIO_CHANNEL_FR }));
		if (pw_stream_connect(a.stream, PW_DIRECTION_INPUT, PW_ID_ANY,
				      PW_STREAM_FLAG_MAP_BUFFERS | PW_STREAM_FLAG_RT_PROCESS, &p, 1) == 0) {
			a.failed = 0;
			pw_main_loop_run(a.loop);
		}
		pw_stream_destroy(a.stream);
	}
	pw_main_loop_destroy(a.loop);
	return a.failed ? -1 : 0;
}
