#include "slip.h"
#include <pipewire/pipewire.h>
#include <stdlib.h>
#include <unistd.h>
#include <spa/param/video/format-utils.h>

#define MAX_RECTS 64
#define CURSOR_META(w, h) \
	(sizeof(struct spa_meta_cursor) + sizeof(struct spa_meta_bitmap) + (w) * (h) * 4)

struct slip_capture {
	struct pw_main_loop *loop;
	struct pw_context *ctx;
	struct pw_core *core;
	struct pw_stream *stream;
	struct spa_hook hook;
	struct slip_capture_callbacks cb;
	void *user;
	struct spa_video_info_raw format;
	int max_fps, width, height;
	int failed;
};

static void deliver_cursor(struct slip_capture *c, struct spa_buffer *b)
{
	struct spa_meta *meta = spa_buffer_find_meta(b, SPA_META_Cursor);
	if (!meta || meta->size < sizeof(struct spa_meta_cursor))
		return;
	const struct spa_meta_cursor *cur = meta->data;
	if (!spa_meta_cursor_is_valid(cur) || cur->bitmap_offset < sizeof(*cur) ||
	    cur->bitmap_offset + sizeof(struct spa_meta_bitmap) > meta->size)
		return; /* position only: the viewer already knows where its own pointer is */

	const struct spa_meta_bitmap *bm = SPA_PTROFF(cur, cur->bitmap_offset, struct spa_meta_bitmap);
	struct slip_cursor out = { .hot_x = cur->hotspot.x, .hot_y = cur->hotspot.y };
	uint64_t end = (uint64_t)cur->bitmap_offset + bm->offset + (uint64_t)bm->stride * bm->size.height;
	if (spa_meta_bitmap_is_valid(bm) && bm->offset >= sizeof(*bm) && bm->size.width && bm->size.height &&
	    bm->stride >= (int32_t)(bm->size.width * 4) && end <= meta->size) {
		out.width = bm->size.width;
		out.height = bm->size.height;
		out.stride = bm->stride;
		out.pixels = SPA_PTROFF(bm, bm->offset, uint8_t);
		out.is_rgba = bm->format == SPA_VIDEO_FORMAT_RGBA;
	}
	c->cb.cursor(c->user, &out);
}

static void deliver_frame(struct slip_capture *c, struct spa_buffer *b)
{
	struct spa_data *d = &b->datas[0];
	const int w = c->format.size.width, h = c->format.size.height;
	/* A cursor-only update carries no picture. */
	if (!d->data || !d->chunk->size || (d->chunk->flags & SPA_CHUNK_FLAG_CORRUPTED))
		return;
	if (d->chunk->stride < w * 4 ||
	    (uint64_t)d->chunk->offset + (uint64_t)d->chunk->stride * h > d->maxsize)
		return;

	struct slip_rect rects[MAX_RECTS];
	int n = 0;
	struct spa_meta *meta = spa_buffer_find_meta(b, SPA_META_VideoDamage);
	if (meta) {
		struct spa_meta_region *r;
		spa_meta_for_each(r, meta) {
			if (!spa_meta_region_is_valid(r))
				break;
			if (n == MAX_RECTS) {
				n = 0; /* too many to list: treat everything as changed */
				break;
			}
			rects[n++] = (struct slip_rect){ r->region.position.x, r->region.position.y,
						       r->region.size.width, r->region.size.height };
		}
	}
	struct spa_meta_header *hdr = spa_buffer_find_meta_data(b, SPA_META_Header, sizeof(*hdr));
	struct slip_frame f = {
		.bgra = SPA_PTROFF(d->data, d->chunk->offset, uint8_t),
		.stride = d->chunk->stride, .width = w, .height = h,
		.rects = rects, .n_rects = n, .pts_ns = hdr ? hdr->pts : 0,
	};
	c->cb.frame(c->user, &f);
}

static void on_process(void *user)
{
	struct slip_capture *c = user;
	struct pw_buffer *b;
	/* Every buffer is processed, because each one lists only its own changes. */
	while ((b = pw_stream_dequeue_buffer(c->stream))) {
		deliver_cursor(c, b->buffer);
		deliver_frame(c, b->buffer);
		pw_stream_queue_buffer(c->stream, b);
	}
}

static void on_param_changed(void *user, uint32_t id, const struct spa_pod *param)
{
	struct slip_capture *c = user;
	if (!param || id != SPA_PARAM_Format || spa_format_video_raw_parse(param, &c->format) < 0)
		return;

	uint8_t buf[2048];
	struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, sizeof(buf));
	const struct spa_pod *p[4];
	p[0] = spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
		SPA_PARAM_BUFFERS_buffers, SPA_POD_CHOICE_RANGE_Int(4, 2, 16),
		SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int((1 << SPA_DATA_MemFd) | (1 << SPA_DATA_MemPtr)));
	p[1] = spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
		SPA_PARAM_META_type, SPA_POD_Id(SPA_META_Header),
		SPA_PARAM_META_size, SPA_POD_Int(sizeof(struct spa_meta_header)));
	p[2] = spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
		SPA_PARAM_META_type, SPA_POD_Id(SPA_META_VideoDamage),
		SPA_PARAM_META_size, SPA_POD_CHOICE_RANGE_Int(
			sizeof(struct spa_meta_region) * MAX_RECTS,
			sizeof(struct spa_meta_region), sizeof(struct spa_meta_region) * MAX_RECTS));
	p[3] = spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
		SPA_PARAM_META_type, SPA_POD_Id(SPA_META_Cursor),
		SPA_PARAM_META_size, SPA_POD_CHOICE_RANGE_Int(
			CURSOR_META(128, 128), CURSOR_META(1, 1), CURSOR_META(512, 512)));
	pw_stream_update_params(c->stream, p, 4);
}

static void on_state(void *user, enum pw_stream_state old, enum pw_stream_state state, const char *error)
{
	struct slip_capture *c = user;
	char msg[256];
	snprintf(msg, sizeof(msg), "capture %s%s%s", pw_stream_state_as_string(state),
		 error ? ": " : "", error ? error : "");
	c->cb.log(c->user, msg);
	if (state == PW_STREAM_STATE_ERROR ||
	    (state == PW_STREAM_STATE_UNCONNECTED && old != PW_STREAM_STATE_CONNECTING)) {
		c->failed = state == PW_STREAM_STATE_ERROR;
		pw_main_loop_quit(c->loop);
	}
}

static const struct pw_stream_events events = {
	PW_VERSION_STREAM_EVENTS,
	.state_changed = on_state,
	.param_changed = on_param_changed,
	.process = on_process,
};

static const struct spa_pod *build_format(struct slip_capture *c, struct spa_pod_builder *b)
{
	struct spa_pod_frame f;
	spa_pod_builder_push_object(b, &f, SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat);
	spa_pod_builder_add(b,
		SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video),
		SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
		SPA_FORMAT_VIDEO_format, SPA_POD_CHOICE_ENUM_Id(3, SPA_VIDEO_FORMAT_BGRx,
			SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRA),
		SPA_FORMAT_VIDEO_framerate, SPA_POD_Fraction(&SPA_FRACTION(0, 1)),
		SPA_FORMAT_VIDEO_maxFramerate, SPA_POD_CHOICE_RANGE_Fraction(&SPA_FRACTION(c->max_fps, 1),
			&SPA_FRACTION(1, 1), &SPA_FRACTION(c->width ? c->max_fps : 1000, 1)), 0);
	if (c->width)
		spa_pod_builder_add(b, SPA_FORMAT_VIDEO_size,
			SPA_POD_Rectangle(&SPA_RECTANGLE(c->width, c->height)), 0);
	else
		spa_pod_builder_add(b, SPA_FORMAT_VIDEO_size,
			SPA_POD_CHOICE_RANGE_Rectangle(&SPA_RECTANGLE(1920, 1080),
				&SPA_RECTANGLE(1, 1), &SPA_RECTANGLE(8192, 8192)), 0);
	return spa_pod_builder_pop(b, &f);
}

struct slip_capture *slip_capture_new(const struct slip_capture_options *o, const struct slip_capture_callbacks *cb, void *user)
{
	pw_init(NULL, NULL);
	struct slip_capture *c = calloc(1, sizeof(*c));
	int fd = o->pw_fd;
	if (!c)
		goto fail;
	c->cb = *cb;
	c->user = user;
	c->max_fps = o->max_fps;
	c->width = o->width;
	c->height = o->height;
	if (!(c->loop = pw_main_loop_new(NULL)) ||
	    !(c->ctx = pw_context_new(pw_main_loop_get_loop(c->loop), NULL, 0)))
		goto fail;
	if (fd >= 0) {
		c->core = pw_context_connect_fd(c->ctx, fd, NULL, 0);
		fd = -1; /* PipeWire closes it, also on failure */
	} else {
		c->core = pw_context_connect(c->ctx, NULL, 0);
	}
	if (!c->core)
		goto fail;

	/* The media type matters: without it the session manager will not link us to the screen. */
	struct pw_properties *props = pw_properties_new(PW_KEY_MEDIA_TYPE, "Video",
		PW_KEY_MEDIA_CATEGORY, "Capture", PW_KEY_MEDIA_ROLE, "Screen", NULL);
	if (o->serial)
		pw_properties_setf(props, PW_KEY_TARGET_OBJECT, "%llu", (unsigned long long)o->serial);
	if (!(c->stream = pw_stream_new(c->core, "slip-host", props)))
		goto fail;
	pw_stream_add_listener(c->stream, &c->hook, &events, c);

	uint8_t buf[1024];
	struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, sizeof(buf));
	const struct spa_pod *p = build_format(c, &b);
	if (pw_stream_connect(c->stream, PW_DIRECTION_INPUT, o->serial ? PW_ID_ANY : o->node_id,
			      PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS, &p, 1) == 0)
		return c;
fail:
	if (fd >= 0)
		close(fd);
	slip_capture_free(c);
	return NULL;
}

int slip_capture_run(struct slip_capture *c)
{
	pw_main_loop_run(c->loop);
	return c->failed ? -1 : 0;
}

struct mode { int width, height, max_fps; };

static int apply_mode(struct spa_loop *loop, bool async, uint32_t seq, const void *data, size_t size, void *user)
{
	struct slip_capture *c = user;
	const struct mode *m = data;
	uint8_t buf[1024];
	struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, sizeof(buf));
	c->width = m->width;
	c->height = m->height;
	c->max_fps = m->max_fps;
	const struct spa_pod *p = build_format(c, &b);
	pw_stream_update_params(c->stream, &p, 1);
	return 0;
}

void slip_capture_request(struct slip_capture *c, int width, int height, int max_fps)
{
	struct mode m = { width, height, max_fps };
	pw_loop_invoke(pw_main_loop_get_loop(c->loop), apply_mode, 0, &m, sizeof(m), false, c);
}

void slip_capture_free(struct slip_capture *c)
{
	if (!c)
		return;
	if (c->stream)
		pw_stream_destroy(c->stream);
	if (c->core)
		pw_core_disconnect(c->core);
	if (c->ctx)
		pw_context_destroy(c->ctx);
	if (c->loop)
		pw_main_loop_destroy(c->loop);
	free(c);
}
