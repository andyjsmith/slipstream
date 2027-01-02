#pragma once
#include <stddef.h>
#include <stdint.h>

struct slip_rect { int32_t x, y, w, h; };

struct slip_frame {
	const uint8_t *bgra;
	int32_t stride, width, height;
	const struct slip_rect *rects; /* changed areas; none means everything changed */
	int32_t n_rects;
	int64_t pts_ns; /* CLOCK_MONOTONIC time the desktop drew it */
};

struct slip_cursor {
	int32_t width, height, hot_x, hot_y, stride;
	const uint8_t *pixels; /* NULL when the cursor has no image */
	int32_t is_rgba;       /* otherwise BGRA; both premultiplied */
};

struct slip_capture_callbacks {
	void (*frame)(void *user, const struct slip_frame *);
	void (*cursor)(void *user, const struct slip_cursor *);
	void (*log)(void *user, const char *);
};

struct slip_capture;
struct slip_capture_options {
	int pw_fd;       /* connection from the portal, now owned by the capture; -1 for the session's own */
	uint32_t node_id;
	uint64_t serial; /* preferred over node_id when not 0 */
	int max_fps;
	int width, height; /* 0 accepts any size; otherwise the source is asked for this one */
};
struct slip_capture *slip_capture_new(const struct slip_capture_options *, const struct slip_capture_callbacks *cb, void *user);
/* Blocks until the stream ends. Returns 0 if it ended without an error. */
int slip_capture_run(struct slip_capture *);
/* Asks a source with a flexible size for another one. Safe from any thread while the capture exists. */
void slip_capture_request(struct slip_capture *, int width, int height, int max_fps);
void slip_capture_free(struct slip_capture *);

/* A virtual sound output. Blocks, passing on whatever programs play as interleaved stereo at 48 kHz. */
int slip_audio_run(void (*samples)(void *user, const int16_t *, int32_t frames), void *user);

/* A virtual microphone. Blocks until wanted returns 0; it is asked several times a second. fill writes interleaved
 * stereo at 48 kHz. recording is told when programs start and stop to listen. */
struct slip_microphone_callbacks {
	void (*fill)(void *user, int16_t *, int32_t frames);
	void (*recording)(void *user, int32_t on);
	int32_t (*wanted)(void *user);
};
int slip_microphone_run(const struct slip_microphone_callbacks *, void *user);

/* Converts one macroblock-aligned area to BT.709 limited-range NV12. x, y and w must be even. */
void slip_bgra_to_nv12(const uint8_t *bgra, int stride, uint8_t *y_plane, uint8_t *uv_plane,
		     int pitch, int x, int y, int w, int h);

struct slip_encoder;
struct slip_encoder_config { int width, height, fps, threads, max_kbps, buffer_kbit, thorough; float quality; };
struct slip_encoder *slip_encoder_new(const struct slip_encoder_config *);
/* Changes the bandwidth from the next picture on. Returns 0 if that worked. */
int slip_encoder_limit(struct slip_encoder *, int max_kbps, int buffer_kbit);
/* unchanged: one byte per macroblock, 1 if identical to the previous picture; may be NULL.
 * Returns the size in bytes or a negative number. *out stays valid until the next call. */
int slip_encoder_encode(struct slip_encoder *, uint8_t *y, uint8_t *uv, int pitch, uint8_t *unchanged,
		      int force_keyframe, const uint8_t **out, int *is_keyframe);
void slip_encoder_free(struct slip_encoder *);

/* The same on a graphics card. kind 0 is VA-API, 1 is NVENC, 2 is Media Foundation, 3 is VideoToolbox. why has room for 200 bytes, and says what is wrong. */
struct slip_gpu;
struct slip_gpu *slip_gpu_new(int kind, const struct slip_encoder_config *, char *why);
const char *slip_gpu_name(const struct slip_gpu *);
/* Copies a picture to the card. unchanged is as above, compared to the last upload. There is room for SLIP_GPU_SLOTS
 * pictures, so that one thread can upload the next while another encodes. */
#define SLIP_GPU_SLOTS 2
int slip_gpu_upload(struct slip_gpu *, int slot, const uint8_t *y, const uint8_t *uv, int pitch, const uint8_t *unchanged);
/* Encodes what was uploaded there. */
int slip_gpu_encode(struct slip_gpu *, int slot, int force_keyframe, const uint8_t **out, int *is_keyframe);
int slip_gpu_limit(struct slip_gpu *, int max_kbps, int buffer_kbit);
void slip_gpu_free(struct slip_gpu *);

/* OpenGL on a graphics card, to read pictures that another process drew there. Everything must be called on one thread. why is as above. */
struct slip_gl;
struct slip_gl *slip_gl_new(const char *path, char *why);
/* Replaces the picture. The files still belong to the caller. Returns 0 if that worked. */
int slip_gl_import(struct slip_gl *, int width, int height, uint32_t fourcc, uint64_t modifier, int planes, const int *fds,
		   const uint32_t *offsets, const uint32_t *strides, char *why);
/* Copies a part of it as it is now, in the order of its rows in memory. Returns 0 if that worked. */
int slip_gl_read(struct slip_gl *, int x, int y, int w, int h, uint8_t *bgra, int stride);
void slip_gl_free(struct slip_gl *);
