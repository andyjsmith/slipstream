#include "slip.h"
#include <stdlib.h>
#include <x264.h>

/* One build runs everywhere, and the best version is picked at run time. The SSE one matters: many
 * hypervisors hide AVX2 from their guests by default. (GCC's target_clones does not work on Windows.) */
static inline __attribute__((always_inline)) void rows(const uint8_t *bgra, int stride, uint8_t *yp, uint8_t *uvp,
						       int pitch, int x, int y, int w, int h)
{
	for (int j = y; j < y + h; j++) {
		const uint8_t *restrict s = bgra + (size_t)j * stride + x * 4;
		uint8_t *restrict d = yp + (size_t)j * pitch + x;
		for (int i = 0; i < w; i++)
			d[i] = (uint8_t)((16 * s[i * 4] + 157 * s[i * 4 + 1] + 47 * s[i * 4 + 2] + 128 + (16 << 8)) >> 8);
	}
	for (int j = y; j + 1 < y + h; j += 2) {
		const uint8_t *restrict a = bgra + (size_t)j * stride + x * 4, *restrict b = a + stride;
		uint8_t *restrict d = uvp + (size_t)(j / 2) * pitch + x;
		for (int i = 0; i < w / 2; i++) {
			int bl = a[i * 8] + a[i * 8 + 4] + b[i * 8] + b[i * 8 + 4];
			int gr = a[i * 8 + 1] + a[i * 8 + 5] + b[i * 8 + 1] + b[i * 8 + 5];
			int rd = a[i * 8 + 2] + a[i * 8 + 6] + b[i * 8 + 2] + b[i * 8 + 6];
			d[i * 2] = (uint8_t)((112 * bl - 86 * gr - 26 * rd + 512 + (128 << 10)) >> 10);
			d[i * 2 + 1] = (uint8_t)((112 * rd - 102 * gr - 10 * bl + 512 + (128 << 10)) >> 10);
		}
	}
}

#define VERSION(name, target_)                                                                                 \
	target_ static void name(const uint8_t *b, int s, uint8_t *yp, uint8_t *uvp, int p, int x, int y,      \
				 int w, int h)                                                                 \
	{                                                                                                      \
		rows(b, s, yp, uvp, p, x, y, w, h);                                                            \
	}
#ifdef __x86_64__
VERSION(rows_avx2, __attribute__((target("avx2"))))
VERSION(rows_sse4, __attribute__((target("sse4.2"))))
#endif
VERSION(rows_any, )

#if defined(__x86_64__) && defined(__APPLE__)
/* Rust links without what the compiler's own question needs. Every Mac that gets here has the lesser one. */
#include <sys/sysctl.h>
static int has_avx2(void)
{
	static int known = -1;
	size_t n = sizeof known;
	if (known < 0 && sysctlbyname("hw.optional.avx2_0", &known, &n, NULL, 0))
		known = 0;
	return known;
}
#define has_sse4() 1
#elif defined(__x86_64__)
#define has_avx2() __builtin_cpu_supports("avx2")
#define has_sse4() __builtin_cpu_supports("sse4.2")
#endif

void slip_bgra_to_nv12(const uint8_t *bgra, int stride, uint8_t *yp, uint8_t *uvp, int pitch,
		     int x, int y, int w, int h)
{
#ifdef __x86_64__
	if (has_avx2())
		rows_avx2(bgra, stride, yp, uvp, pitch, x, y, w, h);
	else if (has_sse4())
		rows_sse4(bgra, stride, yp, uvp, pitch, x, y, w, h);
	else
#endif
		rows_any(bgra, stride, yp, uvp, pitch, x, y, w, h);
}

struct slip_encoder { x264_t *x; int64_t frame; int max_kbps, buffer_kbit; };

struct slip_encoder *slip_encoder_new(const struct slip_encoder_config *c)
{
	x264_param_t p;
	if (x264_param_default_preset(&p, c->thorough ? "fast" : "ultrafast", "zerolatency") < 0)
		return NULL;
	p.i_log_level = X264_LOG_WARNING;
	p.i_width = c->width;
	p.i_height = c->height;
	p.i_csp = X264_CSP_NV12;
	p.i_threads = c->threads;
	p.b_sliced_threads = c->threads > 1;
	p.i_fps_num = c->fps;
	p.i_fps_den = 1;
	/* Real timestamps would need b_vfr_input, which makes x264 hold every frame back by one. */
	p.b_vfr_input = 0;
	p.i_keyint_max = X264_KEYINT_MAX_INFINITE;
	p.b_repeat_headers = 1;
	p.b_annexb = 1;
	p.analyse.b_mb_info = 1;
	if (c->thorough) {
		/* What moves on a desktop often goes much further than in films. */
		p.analyse.i_me_method = X264_ME_UMH;
		p.analyse.i_me_range = 64;
	}
	p.rc.i_rc_method = X264_RC_CRF;
	p.rc.f_rf_constant = c->quality;
	/* Whatever slip_encoder_limit says later. There has to be a limit now for it to be changeable. */
	p.rc.i_vbv_max_bitrate = c->max_kbps;
	p.rc.i_vbv_buffer_size = c->buffer_kbit;
	p.vui.b_fullrange = 0;
	p.vui.i_colorprim = 1;
	p.vui.i_transfer = 1;
	p.vui.i_colmatrix = 1;
	if (x264_param_apply_profile(&p, "high") < 0)
		return NULL;

	struct slip_encoder *e = calloc(1, sizeof(*e));
	if (e && !(e->x = x264_encoder_open(&p))) {
		free(e);
		e = NULL;
	}
	if (e) {
		e->max_kbps = c->max_kbps;
		e->buffer_kbit = c->buffer_kbit;
	}
	return e;
}

int slip_encoder_limit(struct slip_encoder *e, int max_kbps, int buffer_kbit)
{
	x264_param_t p;
	if (e->max_kbps == max_kbps && e->buffer_kbit == buffer_kbit)
		return 0;
	x264_encoder_parameters(e->x, &p);
	p.rc.i_vbv_max_bitrate = e->max_kbps = max_kbps;
	p.rc.i_vbv_buffer_size = e->buffer_kbit = buffer_kbit;
	return x264_encoder_reconfig(e->x, &p);
}

int slip_encoder_encode(struct slip_encoder *e, uint8_t *y, uint8_t *uv, int pitch, uint8_t *unchanged,
		      int force, const uint8_t **out, int *key)
{
	x264_picture_t in, res;
	x264_picture_init(&in);
	in.img.i_csp = X264_CSP_NV12;
	in.img.i_plane = 2;
	in.img.plane[0] = y;
	in.img.plane[1] = uv;
	in.img.i_stride[0] = in.img.i_stride[1] = pitch;
	in.i_pts = e->frame++;
	in.i_type = force ? X264_TYPE_IDR : X264_TYPE_AUTO;
	in.prop.mb_info = force ? NULL : unchanged;

	x264_nal_t *nal;
	int count;
	int size = x264_encoder_encode(e->x, &nal, &count, &in, &res);
	if (size > 0) {
		*out = nal[0].p_payload; /* x264 lays the NAL units out back to back */
		*key = res.b_keyframe;
	}
	return size;
}

void slip_encoder_free(struct slip_encoder *e)
{
	if (e) {
		x264_encoder_close(e->x);
		free(e);
	}
}
