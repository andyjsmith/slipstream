/* H.264 on Intel and AMD graphics cards, through VA-API. The library is loaded only when it is there. */
#include "gpu.h"
#include <dlfcn.h>
#include <fcntl.h>
#include <math.h>
#include <stdlib.h>
#include <unistd.h>
#include <va/va.h>
#include <va/va_drm.h>
#include <va/va_enc_h264.h>

#define FUNCTIONS(X)                                                                                                   \
	X(vaInitialize) X(vaTerminate) X(vaQueryVendorString) X(vaErrorStr) X(vaMaxNumEntrypoints)                     \
	X(vaQueryConfigEntrypoints) X(vaGetConfigAttributes) X(vaCreateConfig) X(vaDestroyConfig)                      \
	X(vaCreateSurfaces) X(vaDestroySurfaces) X(vaCreateContext) X(vaDestroyContext) X(vaCreateBuffer)              \
	X(vaDestroyBuffer) X(vaMapBuffer) X(vaUnmapBuffer) X(vaBeginPicture) X(vaRenderPicture) X(vaEndPicture)        \
	X(vaSyncSurface) X(vaDeriveImage) X(vaCreateImage) X(vaPutImage) X(vaDestroyImage) X(vaSetInfoCallback)        \
	X(vaSetErrorCallback)

static struct {
#define X(f) __typeof__(&f) f;
	FUNCTIONS(X)
#undef X
	__typeof__(&vaGetDisplayDRM) vaGetDisplayDRM;
	int ready;
} va;

static int load(void)
{
	if (va.ready)
		return va.ready > 0;
	void *base = dlopen("libva.so.2", RTLD_NOW | RTLD_GLOBAL), *drm = dlopen("libva-drm.so.2", RTLD_NOW);
	int ok = base && drm && (va.vaGetDisplayDRM = (__typeof__(&vaGetDisplayDRM))dlsym(drm, "vaGetDisplayDRM"));
	/* Both stay loaded: drivers do not survive being taken away. */
#define X(f) ok = ok && (va.f = (__typeof__(&f))dlsym(base, #f));
	FUNCTIONS(X)
#undef X
	va.ready = ok ? 1 : -1;
	return ok;
}

struct bits { uint8_t data[128]; int n; };

static void put(struct bits *b, unsigned v, int count)
{
	while (count--) {
		if ((v >> count) & 1)
			b->data[b->n / 8] |= 0x80 >> (b->n % 8);
		b->n++;
	}
}

static void ue(struct bits *b, unsigned v)
{
	int len = 32 - __builtin_clz(v + 1);
	put(b, 0, len - 1);
	put(b, v + 1, len);
}

static void se(struct bits *b, int v)
{
	ue(b, v > 0 ? 2 * v - 1 : -2 * v);
}

static void start(struct bits *b, int ref_idc, int type)
{
	memset(b, 0, sizeof(*b));
	put(b, 1, 32);
	put(b, ref_idc << 5 | type, 8);
}

static void trail(struct bits *b)
{
	put(b, 1, 1);
	b->n = (b->n + 7) & ~7;
}

enum { FRAME_NUM_BITS = 8, SLICES = 4, TRIES = 3 };

struct vaapi {
	struct slip_gpu base;
	int fd;
	VADisplay dpy;
	VAConfigID config;
	VAContextID context;
	VASurfaceID input[SLIP_GPU_SLOTS], recon[2];
	VABufferID coded;
	VAImage image[SLIP_GPU_SLOTS]; /* of the inputs, if their memory can be written to directly */
	uint8_t *stale[SLIP_GPU_SLOTS]; /* rows of blocks in each input that are not from the last picture */
	int derived, mapped, packed;
	int width, height, bw, bh, fps, slices, level;
	int base_qp, qp, last_key_qp;
	double kbit_per_frame, buffer_kbit, room; /* what the network takes; like x264's buffer */
	unsigned frame, idr;    /* since the last keyframe; which keyframe */
	int current;            /* the one of recon to draw to next */
	int started;
	uint8_t *out;
	size_t out_size;
};

static int level_for(int w, int h, int fps)
{
	static const struct { int idc; long size, rate; } levels[] = {
		{ 31, 3600, 108000 }, { 40, 8192, 245760 }, { 42, 8704, 522240 }, { 50, 22080, 589824 },
		{ 51, 36864, 983040 }, { 52, 36864, 2073600 }, { 60, 139264, 4177920 }, { 61, 139264, 8355840 },
	};
	long size = (long)w * h;
	for (size_t i = 0; i < sizeof(levels) / sizeof(*levels); i++)
		if (size <= levels[i].size && size * fps <= levels[i].rate)
			return levels[i].idc;
	return 62;
}

static void sps(const struct vaapi *v, struct bits *b)
{
	start(b, 3, 7);
	put(b, 100, 8); /* High */
	put(b, 0, 8);
	put(b, v->level, 8);
	ue(b, 0);
	ue(b, 1); /* 4:2:0 */
	ue(b, 0);
	ue(b, 0);
	put(b, 0, 2);
	ue(b, FRAME_NUM_BITS - 4);
	ue(b, 2); /* pictures are shown in the order they come */
	ue(b, 1); /* one reference */
	put(b, 0, 1);
	ue(b, v->bw - 1);
	ue(b, v->bh - 1);
	put(b, 1, 1); /* frames */
	put(b, 1, 1);
	int right = (v->bw * 16 - v->width) / 2, bottom = (v->bh * 16 - v->height) / 2;
	put(b, right || bottom, 1);
	if (right || bottom) {
		ue(b, 0);
		ue(b, right);
		ue(b, 0);
		ue(b, bottom);
	}
	put(b, 1, 1);  /* VUI */
	put(b, 0, 2);  /* aspect ratio, overscan */
	put(b, 1, 1);
	put(b, 5, 3);
	put(b, 0, 1);  /* limited range */
	put(b, 1, 1);
	put(b, 1, 8);  /* BT.709 */
	put(b, 1, 8);
	put(b, 1, 8);
	put(b, 0, 1);
	put(b, 1, 1);
	put(b, 1, 32);
	put(b, 2 * v->fps, 32);
	put(b, 0, 4);  /* fixed rate, two HRDs, picture structure */
	put(b, 1, 1);  /* tells decoders that they need not hold anything back */
	put(b, 1, 1);
	ue(b, 0);
	ue(b, 0);
	ue(b, 16);
	ue(b, 16);
	ue(b, 0);
	ue(b, 1);
	trail(b);
}

static void pps(const struct vaapi *v, struct bits *b)
{
	start(b, 3, 8);
	ue(b, 0);
	ue(b, 0);
	put(b, 1, 1); /* CABAC */
	put(b, 0, 1);
	ue(b, 0);
	ue(b, 0);
	ue(b, 0);
	put(b, 0, 3);
	se(b, v->base_qp - 26);
	se(b, 0);
	se(b, 0);
	put(b, 1, 1); /* slices say how to deblock */
	put(b, 0, 2);
	put(b, 1, 1); /* 8x8 transform */
	put(b, 0, 1);
	se(b, 0);
	trail(b);
}

static void slice_header(const struct vaapi *v, struct bits *b, int first, int key, int qp)
{
	start(b, 3, key ? 5 : 1);
	ue(b, first);
	ue(b, key ? 7 : 5);
	ue(b, 0);
	put(b, v->frame & ((1 << FRAME_NUM_BITS) - 1), FRAME_NUM_BITS);
	if (key) {
		ue(b, v->idr & 1);
		put(b, 0, 2);
	} else {
		put(b, 0, 3); /* as many references as usual, in the usual order, none forgotten */
		ue(b, 0);
	}
	se(b, qp - v->base_qp);
	ue(b, 2); /* not across slices */
	se(b, 0);
	se(b, 0);
}

static int render(struct vaapi *v, VABufferType type, const void *data, unsigned size)
{
	VABufferID id;
	if (va.vaCreateBuffer(v->dpy, v->context, type, size, 1, (void *)data, &id))
		return -1;
	int bad = va.vaRenderPicture(v->dpy, v->context, &id, 1) != 0;
	va.vaDestroyBuffer(v->dpy, id);
	return -bad;
}

static int render_header(struct vaapi *v, VAEncPackedHeaderType type, unsigned kind, const struct bits *b)
{
	if (!(v->packed & kind))
		return 0;
	VAEncPackedHeaderParameterBuffer p = { .type = type, .bit_length = b->n };
	return render(v, VAEncPackedHeaderParameterBufferType, &p, sizeof(p)) |
	       render(v, VAEncPackedHeaderDataBufferType, b->data, (b->n + 7) / 8);
}

/* Copies what changed since the last picture there. */
static int upload(struct slip_gpu *g, int slot, const uint8_t *y, const uint8_t *uv, int pitch, const uint8_t *unchanged)
{
	struct vaapi *v = (struct vaapi *)g;
	const VAImage *image = &v->image[slot];
	uint8_t *to;
	if (va.vaMapBuffer(v->dpy, image->buf, (void **)&to))
		return -1;
	for (int row = 0; row < v->bh; row++) {
		const uint8_t *u = unchanged + (size_t)row * v->bw;
		if (!u[0] || memcmp(u, u + 1, v->bw - 1))
			for (int i = 0; i < SLIP_GPU_SLOTS; i++)
				v->stale[i][row] = 1;
		if (!v->stale[slot][row] && v->derived)
			continue;
		v->stale[slot][row] = 0;
		for (int i = row * 16; i < row * 16 + 16; i++)
			memcpy(to + image->offsets[0] + (size_t)i * image->pitches[0], y + (size_t)i * pitch, v->bw * 16);
		for (int i = row * 8; i < row * 8 + 8; i++)
			memcpy(to + image->offsets[1] + (size_t)i * image->pitches[1], uv + (size_t)i * pitch, v->bw * 16);
	}
	int bad = va.vaUnmapBuffer(v->dpy, image->buf);
	if (!bad && !v->derived)
		bad = va.vaPutImage(v->dpy, v->input[slot], image->image_id, 0, 0, v->bw * 16, v->bh * 16, 0, 0, v->bw * 16, v->bh * 16);
	return bad ? -1 : 0;
}

/* Encodes the input with this quality. Returns the size or a negative number. */
static long encode_once(struct vaapi *v, int slot, int key, int qp)
{
	struct bits b;
	const int bad_picture = VA_PICTURE_H264_INVALID;
	VAPictureH264 none = { .picture_id = VA_INVALID_ID, .flags = bad_picture };
	VAPictureH264 now = { .picture_id = v->recon[v->current], .frame_idx = v->frame & ((1 << FRAME_NUM_BITS) - 1),
			      .flags = VA_PICTURE_H264_SHORT_TERM_REFERENCE,
			      .TopFieldOrderCnt = (int)v->frame * 2, .BottomFieldOrderCnt = (int)v->frame * 2 };
	VAPictureH264 last = { .picture_id = v->recon[!v->current], .frame_idx = (v->frame - 1) & ((1 << FRAME_NUM_BITS) - 1),
			       .flags = VA_PICTURE_H264_SHORT_TERM_REFERENCE,
			       .TopFieldOrderCnt = (int)v->frame * 2 - 2, .BottomFieldOrderCnt = (int)v->frame * 2 - 2 };
	if (va.vaBeginPicture(v->dpy, v->context, v->input[slot]))
		return -1;
	int bad = 0;
	if (key) {
		VAEncSequenceParameterBufferH264 s = {
			.level_idc = v->level, .intra_period = 1 << 20, .intra_idr_period = 1 << 20, .ip_period = 1,
			.max_num_ref_frames = 1, .picture_width_in_mbs = v->bw, .picture_height_in_mbs = v->bh,
			.frame_cropping_flag = v->bw * 16 != v->width || v->bh * 16 != v->height,
			.frame_crop_right_offset = (v->bw * 16 - v->width) / 2,
			.frame_crop_bottom_offset = (v->bh * 16 - v->height) / 2,
			.time_scale = 2 * v->fps, .num_units_in_tick = 1,
		};
		s.seq_fields.bits.chroma_format_idc = 1;
		s.seq_fields.bits.frame_mbs_only_flag = 1;
		s.seq_fields.bits.direct_8x8_inference_flag = 1;
		s.seq_fields.bits.log2_max_frame_num_minus4 = FRAME_NUM_BITS - 4;
		s.seq_fields.bits.pic_order_cnt_type = 2;
		bad |= render(v, VAEncSequenceParameterBufferType, &s, sizeof(s));
	}
	VAEncPictureParameterBufferH264 p = {
		.CurrPic = now, .coded_buf = v->coded, .frame_num = v->frame & ((1 << FRAME_NUM_BITS) - 1), .pic_init_qp = v->base_qp,
	};
	for (int i = 0; i < 16; i++)
		p.ReferenceFrames[i] = none;
	if (!key)
		p.ReferenceFrames[0] = last;
	p.pic_fields.bits.idr_pic_flag = key;
	p.pic_fields.bits.reference_pic_flag = 1;
	p.pic_fields.bits.entropy_coding_mode_flag = 1;
	p.pic_fields.bits.transform_8x8_mode_flag = 1;
	p.pic_fields.bits.deblocking_filter_control_present_flag = 1;
	bad |= render(v, VAEncPictureParameterBufferType, &p, sizeof(p));
	if (key) {
		sps(v, &b);
		bad |= render_header(v, VAEncPackedHeaderSequence, VA_ENC_PACKED_HEADER_SEQUENCE, &b);
		pps(v, &b);
		bad |= render_header(v, VAEncPackedHeaderPicture, VA_ENC_PACKED_HEADER_PICTURE, &b);
	}
	for (int i = 0; i < v->slices; i++) {
		int from = v->bh * i / v->slices, to = v->bh * (i + 1) / v->slices;
		VAEncSliceParameterBufferH264 s = {
			.macroblock_address = from * v->bw, .num_macroblocks = (to - from) * v->bw,
			.macroblock_info = VA_INVALID_ID, .slice_type = key ? 2 : 0, .idr_pic_id = v->idr & 1,
			.slice_qp_delta = qp - v->base_qp, .disable_deblocking_filter_idc = 2,
		};
		for (int j = 0; j < 32; j++)
			s.RefPicList0[j] = s.RefPicList1[j] = none;
		if (!key)
			s.RefPicList0[0] = last;
		slice_header(v, &b, from * v->bw, key, qp);
		bad |= render_header(v, VAEncPackedHeaderSlice, VA_ENC_PACKED_HEADER_SLICE, &b);
		bad |= render(v, VAEncSliceParameterBufferType, &s, sizeof(s));
	}
	bad |= va.vaEndPicture(v->dpy, v->context) != 0;
	if (bad || va.vaSyncSurface(v->dpy, v->input[slot]))
		return -1;

	VACodedBufferSegment *seg;
	if (va.vaMapBuffer(v->dpy, v->coded, (void **)&seg))
		return -1;
	size_t n = 0;
	for (VACodedBufferSegment *s = seg; s; s = s->next) {
		if (s->status & VA_CODED_BUF_STATUS_SLICE_OVERFLOW_MASK || n + s->size > v->out_size) {
			va.vaUnmapBuffer(v->dpy, v->coded);
			return -1;
		}
		memcpy(v->out + n, s->buf, s->size);
		n += s->size;
	}
	va.vaUnmapBuffer(v->dpy, v->coded);
	return n ? (long)n : -1;
}

static int encode(struct slip_gpu *g, int slot, int force, const uint8_t **out, int *key)
{
	struct vaapi *v = (struct vaapi *)g;
	const int is_key = force || !v->started;
	if (is_key) {
		v->frame = 0;
		v->idr++;
	}
	v->room = fmin(v->buffer_kbit, v->room + v->kbit_per_frame);
	/* Constant quality, but no more than the network takes. The first try is a guess from the last picture. A picture that
	 * turns out too large is encoded again: that costs a moment here, and sending it would cost far more. */
	int qp = is_key ? v->last_key_qp : v->qp;
	long n = -1;
	for (int i = 0; i < TRIES; i++) {
		if ((n = encode_once(v, slot, is_key, qp)) < 0)
			return -1;
		double over = n * 8 / 1000.0 / fmax(v->room, 1);
		if (over <= 1.05 || qp >= 51 || i == TRIES - 1)
			break;
		qp = (int)fmin(51, qp + ceil(6 * log2(over)) + 1);
	}
	double took = n * 8 / 1000.0;
	v->room = fmax(v->room - took, 0);
	/* Six steps halve the size. Back to the wanted quality as soon as there would be room for it. */
	double next = fmin(v->buffer_kbit, v->room + v->kbit_per_frame);
	int better = took > 0 ? (int)floor(6 * log2(fmax(next, 1) / took)) - 1 : 6;
	int then = qp - (better > 0 ? (better > 4 ? 4 : better) : 0);
	then = then < v->base_qp ? v->base_qp : then;
	if (is_key)
		v->last_key_qp = then;
	if (!is_key || then > v->qp)
		v->qp = then;
	v->frame++;
	v->current = !v->current;
	v->started = 1;
	*out = v->out;
	*key = is_key;
	return (int)n;
}

static int limit(struct slip_gpu *g, int max_kbps, int buffer_kbit)
{
	struct vaapi *v = (struct vaapi *)g;
	v->kbit_per_frame = (double)max_kbps / v->fps;
	v->buffer_kbit = buffer_kbit;
	return 0;
}

static void destroy(struct slip_gpu *g)
{
	struct vaapi *v = (struct vaapi *)g;
	if (v->dpy) {
		for (int i = 0; i < SLIP_GPU_SLOTS; i++)
			if (v->image[i].image_id != VA_INVALID_ID)
				va.vaDestroyImage(v->dpy, v->image[i].image_id);
		if (v->coded != VA_INVALID_ID)
			va.vaDestroyBuffer(v->dpy, v->coded);
		if (v->context != VA_INVALID_ID)
			va.vaDestroyContext(v->dpy, v->context);
		if (v->input[0] != VA_INVALID_ID)
			va.vaDestroySurfaces(v->dpy, v->input, SLIP_GPU_SLOTS);
		if (v->recon[0] != VA_INVALID_ID)
			va.vaDestroySurfaces(v->dpy, v->recon, 2);
		if (v->config != VA_INVALID_ID)
			va.vaDestroyConfig(v->dpy, v->config);
		va.vaTerminate(v->dpy);
	}
	if (v->fd >= 0)
		close(v->fd);
	for (int i = 0; i < SLIP_GPU_SLOTS; i++)
		free(v->stale[i]);
	free(v->out);
	free(v);
}

static void quiet(void *user, const char *text)
{
	(void)user;
	(void)text;
}

static struct slip_gpu *open_device(const struct slip_encoder_config *c, const char *path, char *why)
{
	struct vaapi *v = calloc(1, sizeof(*v));
	if (!v)
		return NULL;
	v->base = (struct slip_gpu){ .upload = upload, .encode = encode, .limit = limit, .free = destroy };
	v->coded = v->context = v->config = v->input[0] = v->recon[0] = VA_INVALID_ID;
	for (int i = 0; i < SLIP_GPU_SLOTS; i++)
		v->image[i].image_id = VA_INVALID_ID;
	if ((v->fd = open(path, O_RDWR | O_CLOEXEC)) < 0)
		FAIL("%s cannot be opened", path);
	if (!(v->dpy = va.vaGetDisplayDRM(v->fd)))
		FAIL("%s has no VA-API", path);
	va.vaSetInfoCallback(v->dpy, quiet, NULL);
	va.vaSetErrorCallback(v->dpy, quiet, NULL);
	int major, minor;
	if (va.vaInitialize(v->dpy, &major, &minor))
		FAIL("%s has no VA-API driver", path);

	VAEntrypoint entries[64];
	int n = va.vaMaxNumEntrypoints(v->dpy);
	if (n > 64 || va.vaQueryConfigEntrypoints(v->dpy, VAProfileH264High, entries, &n))
		n = 0;
	/* The low-power one needs up to twice the data for the same picture, but some cards have no other. */
	VAEntrypoint entry = 0;
	const char *want = getenv("SLIP_VAAPI_ENTRY");
	for (int i = 0; i < n; i++)
		if (entries[i] == VAEntrypointEncSlice && !(want && !strcmp(want, "low")))
			entry = VAEntrypointEncSlice;
		else if (entries[i] == VAEntrypointEncSliceLP && !entry)
			entry = VAEntrypointEncSliceLP;
	if (!entry)
		FAIL("the graphics driver does not encode H.264");
	VAConfigAttrib a[] = { { .type = VAConfigAttribRTFormat }, { .type = VAConfigAttribRateControl },
			       { .type = VAConfigAttribEncPackedHeaders }, { .type = VAConfigAttribEncMaxSlices },
			       { .type = VAConfigAttribMaxPictureWidth }, { .type = VAConfigAttribMaxPictureHeight } };
	va.vaGetConfigAttributes(v->dpy, VAProfileH264High, entry, a, 6);
	if (!(a[0].value & VA_RT_FORMAT_YUV420) || a[1].value == VA_ATTRIB_NOT_SUPPORTED || !(a[1].value & VA_RC_CQP))
		FAIL("the graphics driver lacks constant quality");
	if ((a[4].value != VA_ATTRIB_NOT_SUPPORTED && a[4].value && (unsigned)c->width > a[4].value) ||
	    (a[5].value != VA_ATTRIB_NOT_SUPPORTED && a[5].value && (unsigned)c->height > a[5].value))
		FAIL("%dx%d is too large for the graphics card", c->width, c->height);
	v->packed = a[2].value == VA_ATTRIB_NOT_SUPPORTED ? 0 :
		a[2].value & (VA_ENC_PACKED_HEADER_SEQUENCE | VA_ENC_PACKED_HEADER_PICTURE | VA_ENC_PACKED_HEADER_SLICE);
	a[0].value = VA_RT_FORMAT_YUV420;
	a[1].value = VA_RC_CQP;
	a[2].value = v->packed;
	if (va.vaCreateConfig(v->dpy, VAProfileH264High, entry, a, v->packed ? 3 : 2, &v->config))
		FAIL("the graphics driver refuses the settings");

	v->width = c->width;
	v->height = c->height;
	v->bw = (c->width + 15) / 16;
	v->bh = (c->height + 15) / 16;
	v->fps = c->fps;
	v->level = level_for(v->bw, v->bh, c->fps);
	/* Several slices, because viewers without a decoder of their own take one per processor core. */
	v->slices = a[3].value == VA_ATTRIB_NOT_SUPPORTED || !a[3].value ? 1 : (int)a[3].value < SLICES ? (int)a[3].value : SLICES;
	v->slices = v->slices > v->bh ? v->bh : v->slices;
	/* The same quality as x264's constant rate factor gives. */
	v->base_qp = v->qp = v->last_key_qp = (int)lroundf(c->quality) + 3;
	limit(&v->base, c->max_kbps, c->buffer_kbit);
	v->room = v->buffer_kbit;

	VASurfaceAttrib nv12 = { .type = VASurfaceAttribPixelFormat, .flags = VA_SURFACE_ATTRIB_SETTABLE,
				 .value = { .type = VAGenericValueTypeInteger, .value.i = VA_FOURCC_NV12 } };
	VAStatus s;
	if ((s = va.vaCreateSurfaces(v->dpy, VA_RT_FORMAT_YUV420, v->bw * 16, v->bh * 16, v->input, SLIP_GPU_SLOTS, &nv12, 1)) ||
	    (s = va.vaCreateSurfaces(v->dpy, VA_RT_FORMAT_YUV420, v->bw * 16, v->bh * 16, v->recon, 2, &nv12, 1)))
		FAIL("no memory on the graphics card: %s", va.vaErrorStr(s));
	VASurfaceID all[SLIP_GPU_SLOTS + 2] = { v->recon[0], v->recon[1] };
	memcpy(all + 2, v->input, sizeof(v->input));
	if ((s = va.vaCreateContext(v->dpy, v->config, v->bw * 16, v->bh * 16, VA_PROGRESSIVE, all, SLIP_GPU_SLOTS + 2, &v->context)))
		FAIL("the graphics card's encoder does not start: %s", va.vaErrorStr(s));
	v->out_size = (size_t)v->bw * v->bh * 400 + 65536;
	if (!(v->out = malloc(v->out_size)) ||
	    (s = va.vaCreateBuffer(v->dpy, v->context, VAEncCodedBufferType, v->out_size, 1, NULL, &v->coded)))
		FAIL("no memory for encoded pictures");
	VAImageFormat f = { .fourcc = VA_FOURCC_NV12, .byte_order = VA_LSB_FIRST, .bits_per_pixel = 12 };
	v->derived = 1;
	for (int i = 0; i < SLIP_GPU_SLOTS; i++) {
		VAImage *image = &v->image[i];
		if (!(v->stale[i] = malloc(v->bh)))
			FAIL("no memory");
		memset(v->stale[i], 1, v->bh);
		if (v->derived && va.vaDeriveImage(v->dpy, v->input[i], image)) {
			image->image_id = VA_INVALID_ID;
			v->derived = 0;
		}
		/* They are all alike, so this can only happen to the first. */
		if (v->derived && (image->format.fourcc != VA_FOURCC_NV12 || !image->pitches[1])) {
			va.vaDestroyImage(v->dpy, image->image_id);
			v->derived = 0;
		}
		if (!v->derived && va.vaCreateImage(v->dpy, &f, v->bw * 16, v->bh * 16, image)) {
			image->image_id = VA_INVALID_ID;
			FAIL("the graphics card's memory cannot be written to");
		}
	}
	snprintf(v->base.name, sizeof(v->base.name), "VA-API%s, %s", entry == VAEntrypointEncSliceLP ? " low power" : "",
		 va.vaQueryVendorString(v->dpy));
	return &v->base;
fail:
	destroy(&v->base);
	return NULL;
}

struct slip_gpu *slip_vaapi_new(const struct slip_encoder_config *c, char *why)
{
	if (!load()) {
		snprintf(why, WHY, "libva is not installed");
		return NULL;
	}
	snprintf(why, WHY, "there is no graphics card");
	for (int i = 128; i < 136; i++) {
		char path[32];
		snprintf(path, sizeof(path), "/dev/dri/renderD%d", i);
		struct slip_gpu *g = access(path, F_OK) ? NULL : open_device(c, path, why);
		if (g)
			return g;
	}
	return NULL;
}
