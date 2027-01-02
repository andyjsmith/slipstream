/* H.264 on the graphics chips of Macs, through VideoToolbox. */
#include "gpu.h"
#include <VideoToolbox/VideoToolbox.h>
#include <math.h>
#include <stdlib.h>

/* If it takes longer than this, it is not coming back. */
#define PATIENCE_NS (700 * (int64_t)NSEC_PER_MSEC)

struct vt {
	struct slip_gpu base;
	VTCompressionSessionRef session;
	CVPixelBufferRef input[SLIP_GPU_SLOTS];
	dispatch_semaphore_t done;
	int width, height, fps, kbps, most;
	float quality;
	int64_t frame;
	OSStatus status;
	int key;
	uint8_t *out;
	size_t size, room;
};

static OSStatus set_int(struct vt *v, CFStringRef key, int value)
{
	CFNumberRef n = CFNumberCreate(NULL, kCFNumberIntType, &value);
	OSStatus r = VTSessionSetProperty(v->session, key, n);
	CFRelease(n);
	return r;
}

static int append(struct vt *v, const uint8_t *data, size_t n)
{
	static const uint8_t start[4] = { 0, 0, 0, 1 };
	if (v->size + n + 4 > v->room) {
		size_t room = (v->size + n + 4) * 2;
		uint8_t *more = realloc(v->out, room);
		if (!more)
			return -1;
		v->out = more;
		v->room = room;
	}
	memcpy(v->out + v->size, start, 4);
	memcpy(v->out + v->size + 4, data, n);
	v->size += n + 4;
	return 0;
}

static void collect(struct vt *v, OSStatus status, VTEncodeInfoFlags flags, CMSampleBufferRef b)
{
	v->status = status ? status : b && !(flags & kVTEncodeInfo_FrameDropped) ? 0 : -1;
	if (v->status)
		return;
	CFArrayRef all = CMSampleBufferGetSampleAttachmentsArray(b, false);
	CFDictionaryRef about = all && CFArrayGetCount(all) ? CFArrayGetValueAtIndex(all, 0) : NULL;
	v->key = !about || !CFDictionaryContainsKey(about, kCMSampleAttachmentKey_NotSync);
	CMFormatDescriptionRef format = CMSampleBufferGetFormatDescription(b);
	size_t n = 0;
	const uint8_t *p;
	int length = 4;
	if (v->key) {
		if (CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format, 0, NULL, NULL, &n, &length))
			n = 0;
		for (size_t i = 0, size; i < n; i++)
			if (CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format, i, &p, &size, NULL, NULL) || append(v, p, size))
				v->status = -2;
	}
	/* Every part comes behind its length instead of a start code. */
	CMBlockBufferRef data = CMSampleBufferGetDataBuffer(b), whole = NULL;
	char *bytes;
	size_t total;
	if (!data || length != 4 || CMBlockBufferCreateContiguous(NULL, data, NULL, NULL, 0, 0, 0, &whole) ||
	    CMBlockBufferGetDataPointer(whole, 0, NULL, &total, &bytes)) {
		v->status = -3;
	} else {
		for (size_t at = 0; at + 4 <= total;) {
			p = (const uint8_t *)bytes + at;
			size_t size = (size_t)p[0] << 24 | (size_t)p[1] << 16 | (size_t)p[2] << 8 | p[3];
			if (size > total - at - 4 || append(v, p + 4, size)) {
				v->status = -4;
				break;
			}
			at += size + 4;
		}
	}
	if (whole)
		CFRelease(whole);
}

/* Comes from a thread of VideoToolbox, while the caller waits for it. */
static void encoded(void *user, void *source, OSStatus status, VTEncodeInfoFlags flags, CMSampleBufferRef b)
{
	struct vt *v = user;
	(void)source;
	collect(v, status, flags, b);
	dispatch_semaphore_signal(v->done);
}

static int vt_upload(struct slip_gpu *g, int slot, const uint8_t *y, const uint8_t *uv, int pitch, const uint8_t *unchanged)
{
	struct vt *v = (struct vt *)g;
	CVPixelBufferRef p = v->input[slot];
	(void)unchanged;
	if (CVPixelBufferLockBaseAddress(p, 0))
		return -1;
	for (int plane = 0; plane < 2; plane++) {
		const uint8_t *from = plane ? uv : y;
		uint8_t *to = CVPixelBufferGetBaseAddressOfPlane(p, plane);
		size_t step = CVPixelBufferGetBytesPerRowOfPlane(p, plane);
		for (int row = 0; row < v->height >> plane; row++)
			memcpy(to + row * step, from + (size_t)row * pitch, v->width);
	}
	CVPixelBufferUnlockBaseAddress(p, 0);
	return 0;
}

static int vt_limit(struct slip_gpu *g, int kbps, int buffer)
{
	struct vt *v = (struct vt *)g;
	(void)buffer;
	if (kbps == v->kbps)
		return 0;
	if (set_int(v, kVTCompressionPropertyKey_AverageBitRate, (kbps < v->most ? kbps : v->most) * 1000))
		return -1;
	v->kbps = kbps;
	return 0;
}

static void end_session(struct vt *v)
{
	if (v->session) {
		/* No callback comes after this. */
		VTCompressionSessionInvalidate(v->session);
		CFRelease(v->session);
	}
	v->session = NULL;
	if (v->done)
		dispatch_release(v->done);
	v->done = NULL;
}

/* Returns 0 if that worked. */
static int start_session(struct vt *v, char *why)
{
	/* In its usual way, the encoder returns every picture only once it gets the next one. */
	const void *keys[] = { kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder, kVTVideoEncoderSpecification_EnableLowLatencyRateControl };
	const void *yes[] = { kCFBooleanTrue, kCFBooleanTrue };
	CFDictionaryRef spec = CFDictionaryCreate(NULL, keys, yes, 2, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
	int kbps = v->kbps;
	v->done = dispatch_semaphore_create(0);
	OSStatus r = VTCompressionSessionCreate(NULL, v->width, v->height, kCMVideoCodecType_H264, spec, NULL, NULL, encoded, v, &v->session);
	CFRelease(spec);
	if (r)
		FAIL("this Mac does not encode %dx%d (%d)", v->width, v->height, (int)r);
#define SET(key, value) VTSessionSetProperty(v->session, key, value)
	SET(kVTCompressionPropertyKey_RealTime, kCFBooleanTrue);
	SET(kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, kCFBooleanTrue);
	if (SET(kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse))
		FAIL("its encoder insists on a delay");
	SET(kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_High_AutoLevel);
	/* The other way makes somewhat smaller pictures, but a large one takes 15 ms instead of 10 on a Mac of 2018. */
	SET(kVTCompressionPropertyKey_H264EntropyMode, kVTH264EntropyMode_CAVLC);
	SET(kVTCompressionPropertyKey_ColorPrimaries, kCMFormatDescriptionColorPrimaries_ITU_R_709_2);
	SET(kVTCompressionPropertyKey_TransferFunction, kCMFormatDescriptionTransferFunction_ITU_R_709_2);
	SET(kVTCompressionPropertyKey_YCbCrMatrix, kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2);
	set_int(v, kVTCompressionPropertyKey_MaxKeyFrameInterval, 1 << 30);
	set_int(v, kVTCompressionPropertyKey_ExpectedFrameRate, v->fps);
	/* Better than this only costs bandwidth. Where that cannot be said, there is no more than a picture that moves as a
	 * whole needs, which is about a tenth of a bit per pixel at the usual quality. */
	v->most = 2000000;
	if (set_int(v, kVTCompressionPropertyKey_MinAllowedFrameQP, (int)lrintf(v->quality))) {
		double kbit = (double)v->width * v->height * v->fps * 0.1 * pow(2, (23 - v->quality) / 6) / 1000;
		v->most = (int)fmin(v->most, fmax(kbit, 2000));
	}
	v->kbps = 0;
	if (vt_limit(&v->base, kbps, 0))
		FAIL("its encoder does not take a bandwidth");
	if ((r = VTCompressionSessionPrepareToEncodeFrames(v->session)))
		FAIL("its encoder does not start (%d)", (int)r);
	return 0;
fail:
	return -1;
}

static int encode_once(struct vt *v, int slot, int force)
{
	const void *k = kVTEncodeFrameOptionKey_ForceKeyFrame, *yes = kCFBooleanTrue;
	CFDictionaryRef options = force ? CFDictionaryCreate(NULL, &k, &yes, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks) : NULL;
	/* Real times would make the encoder save bits after a pause, or waste them. */
	CMTime at = CMTimeMake(v->frame++, v->fps);
	v->size = 0;
	v->status = -5;
	OSStatus r = VTCompressionSessionEncodeFrame(v->session, v->input[slot], at, kCMTimeInvalid, options, NULL, NULL);
	if (options)
		CFRelease(options);
	/* VTCompressionSessionCompleteFrames would wait too, but then every picture becomes a keyframe. */
	if (!r && dispatch_semaphore_wait(v->done, dispatch_time(DISPATCH_TIME_NOW, PATIENCE_NS)))
		r = -6;
	return r ? r : v->status;
}

static int vt_encode(struct slip_gpu *g, int slot, int force, const uint8_t **out, int *key)
{
	struct vt *v = (struct vt *)g;
	char why[WHY];
	OSStatus r = encode_once(v, slot, force);
	/* On a busy Mac it can get stuck, and after sleep it is gone. A new one works. */
	if (r) {
		fprintf(stderr, "the encoder stopped (%d) and starts again\n", (int)r);
		end_session(v);
		r = start_session(v, why) ? -7 : encode_once(v, slot, 1);
	}
	if (r)
		return -abs(r);
	*out = v->out;
	*key = v->key;
	return (int)v->size;
}

static void vt_free(struct slip_gpu *g)
{
	struct vt *v = (struct vt *)g;
	end_session(v);
	for (int i = 0; i < SLIP_GPU_SLOTS; i++)
		CVPixelBufferRelease(v->input[i]);
	free(v->out);
	free(v);
}

struct slip_gpu *slip_vt_new(const struct slip_encoder_config *c, char *why)
{
	struct vt *v = calloc(1, sizeof *v);
	CFDictionaryRef nothing = CFDictionaryCreate(NULL, NULL, NULL, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
	const void *k = kCVPixelBufferIOSurfacePropertiesKey, *value = nothing;
	CFDictionaryRef shared = CFDictionaryCreate(NULL, &k, &value, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
	v->base = (struct slip_gpu){ .upload = vt_upload, .encode = vt_encode, .limit = vt_limit, .free = vt_free };
	v->width = c->width;
	v->height = c->height;
	v->fps = c->fps;
	v->kbps = c->max_kbps;
	v->quality = c->quality;
	if (start_session(v, why))
		goto fail;
	for (int i = 0; i < SLIP_GPU_SLOTS; i++)
		if (CVPixelBufferCreate(NULL, c->width, c->height, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, shared, &v->input[i]))
			FAIL("no memory for pictures");
	snprintf(v->base.name, sizeof v->base.name, "VideoToolbox");
	goto done;
fail:
	vt_free(&v->base);
	v = NULL;
done:
	CFRelease(shared);
	CFRelease(nothing);
	return v ? &v->base : NULL;
}
