/* H.264 on NVIDIA graphics cards. Their driver brings the libraries, which are loaded only when they are there. */
#include "gpu.h"
#include <math.h>
#include <stdlib.h>
#ifdef _WIN32
#include <windows.h>
#define OPEN(name) (void *)LoadLibraryExA(name, NULL, LOAD_LIBRARY_SEARCH_SYSTEM32)
#define FIND(lib, name) (void *)GetProcAddress((HMODULE)(lib), name)
#define CUDA "nvcuda.dll"
#define ENCODE "nvEncodeAPI64.dll"
#define CALL __stdcall
#else
#include <dlfcn.h>
#define OPEN(name) dlopen(name, RTLD_NOW)
#define FIND(lib, name) dlsym(lib, name)
#define CUDA "libcuda.so.1"
#define ENCODE "libnvidia-encode.so.1"
#define CALL
#endif
#include "nvEncodeAPI.h"

typedef void *cu_context;

static struct {
	int (CALL *init)(unsigned);
	int (CALL *device)(int *, int);
	int (CALL *name)(char *, int, int);
	int (CALL *create)(cu_context *, unsigned, int);
	int (CALL *destroy)(cu_context);
	int (CALL *pop)(cu_context *);
	NVENCSTATUS (NVENCAPI *instance)(NV_ENCODE_API_FUNCTION_LIST *);
	NVENCSTATUS (NVENCAPI *version)(uint32_t *);
	int ready;
} nv;

static int load(void)
{
	if (nv.ready)
		return nv.ready > 0;
	void *cuda = OPEN(CUDA), *encode = cuda ? OPEN(ENCODE) : NULL;
	int ok = cuda && encode;
#define GET(field, lib, symbol) ok = ok && (nv.field = (__typeof__(nv.field))FIND(lib, symbol))
	GET(init, cuda, "cuInit");
	GET(device, cuda, "cuDeviceGet");
	GET(name, cuda, "cuDeviceGetName");
	GET(create, cuda, "cuCtxCreate_v2");
	GET(destroy, cuda, "cuCtxDestroy_v2");
	GET(pop, cuda, "cuCtxPopCurrent_v2");
	GET(instance, encode, "NvEncodeAPICreateInstance");
	GET(version, encode, "NvEncodeAPIGetMaxSupportedVersion");
	uint32_t newest = 0;
	ok = ok && !nv.version(&newest) && newest >= (NVENCAPI_MAJOR_VERSION << 4 | NVENCAPI_MINOR_VERSION);
	nv.ready = ok ? 1 : -1;
	return ok;
}

struct nvenc {
	struct slip_gpu base;
	cu_context cuda;
	NV_ENCODE_API_FUNCTION_LIST f;
	void *enc;
	void *input[SLIP_GPU_SLOTS], *output;
	uint32_t pitch[SLIP_GPU_SLOTS];
	NV_ENC_INITIALIZE_PARAMS init;
	NV_ENC_CONFIG config;
	int bw, bh, started;
	uint32_t frame;
	uint8_t *out;
	size_t out_size;
};

static int upload(struct slip_gpu *g, int slot, const uint8_t *y, const uint8_t *uv, int pitch, const uint8_t *unchanged)
{
	struct nvenc *v = (struct nvenc *)g;
	(void)unchanged;
	NV_ENC_LOCK_INPUT_BUFFER in = { .version = NV_ENC_LOCK_INPUT_BUFFER_VER, .inputBuffer = v->input[slot] };
	if (v->f.nvEncLockInputBuffer(v->enc, &in))
		return -1;
	uint8_t *to = in.bufferDataPtr;
	for (int i = 0; i < v->bh * 16; i++)
		memcpy(to + (size_t)i * in.pitch, y + (size_t)i * pitch, v->bw * 16);
	to += (size_t)in.pitch * v->bh * 16;
	for (int i = 0; i < v->bh * 8; i++)
		memcpy(to + (size_t)i * in.pitch, uv + (size_t)i * pitch, v->bw * 16);
	v->pitch[slot] = in.pitch;
	return v->f.nvEncUnlockInputBuffer(v->enc, v->input[slot]) ? -1 : 0;
}

static int encode(struct slip_gpu *g, int slot, int force, const uint8_t **out, int *key)
{
	struct nvenc *v = (struct nvenc *)g;
	force |= !v->started;
	NV_ENC_PIC_PARAMS p = {
		.version = NV_ENC_PIC_PARAMS_VER, .inputWidth = v->init.encodeWidth, .inputHeight = v->init.encodeHeight,
		.inputPitch = v->pitch[slot], .encodePicFlags = force ? NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS : 0,
		.frameIdx = v->frame, .inputTimeStamp = v->frame, .inputBuffer = v->input[slot], .outputBitstream = v->output,
		.bufferFmt = NV_ENC_BUFFER_FORMAT_NV12, .pictureStruct = NV_ENC_PIC_STRUCT_FRAME,
	};
	v->frame++;
	if (v->f.nvEncEncodePicture(v->enc, &p))
		return -1;
	v->started = 1;
	NV_ENC_LOCK_BITSTREAM b = { .version = NV_ENC_LOCK_BITSTREAM_VER, .outputBitstream = v->output };
	if (v->f.nvEncLockBitstream(v->enc, &b))
		return -1;
	size_t n = b.bitstreamSizeInBytes;
	if (n > v->out_size) {
		uint8_t *more = realloc(v->out, n * 2);
		if (more) {
			v->out = more;
			v->out_size = n * 2;
		} else {
			n = 0;
		}
	}
	memcpy(v->out, b.bitstreamBufferPtr, n);
	*key = b.pictureType == NV_ENC_PIC_TYPE_IDR;
	v->f.nvEncUnlockBitstream(v->enc, v->output);
	*out = v->out;
	return n ? (int)n : -1;
}

static void set_limit(struct nvenc *v, int max_kbps, int buffer_kbit)
{
	NV_ENC_RC_PARAMS *rc = &v->config.rcParams;
	/* The numbers are bits in 32 bits. */
	rc->maxBitRate = (uint32_t)fmin(max_kbps * 1000.0, 2e9);
	rc->vbvBufferSize = (uint32_t)fmin(buffer_kbit * 1000.0, 2e9);
	rc->vbvInitialDelay = rc->vbvBufferSize;
}

static int limit(struct slip_gpu *g, int max_kbps, int buffer_kbit)
{
	struct nvenc *v = (struct nvenc *)g;
	uint32_t rate = v->config.rcParams.maxBitRate, buffer = v->config.rcParams.vbvBufferSize;
	set_limit(v, max_kbps, buffer_kbit);
	if (rate == v->config.rcParams.maxBitRate && buffer == v->config.rcParams.vbvBufferSize)
		return 0;
	NV_ENC_RECONFIGURE_PARAMS r = { .version = NV_ENC_RECONFIGURE_PARAMS_VER, .reInitEncodeParams = v->init };
	return v->f.nvEncReconfigureEncoder(v->enc, &r);
}

static void destroy(struct slip_gpu *g)
{
	struct nvenc *v = (struct nvenc *)g;
	if (v->enc) {
		for (int i = 0; i < SLIP_GPU_SLOTS; i++)
			if (v->input[i])
				v->f.nvEncDestroyInputBuffer(v->enc, v->input[i]);
		if (v->output)
			v->f.nvEncDestroyBitstreamBuffer(v->enc, v->output);
		v->f.nvEncDestroyEncoder(v->enc);
	}
	if (v->cuda)
		nv.destroy(v->cuda);
	free(v->out);
	free(v);
}

struct slip_gpu *slip_nvenc_new(const struct slip_encoder_config *c, char *why)
{
	struct nvenc *v = NULL;
	int device, n;
	if (!load())
		FAIL("there is no NVIDIA driver, or it is too old");
	if ((n = nv.init(0)) || (n = nv.device(&device, 0)))
		FAIL("there is no NVIDIA graphics card (CUDA error %d)", n);
	if (!(v = calloc(1, sizeof(*v))))
		FAIL("no memory");
	v->base = (struct slip_gpu){ .upload = upload, .encode = encode, .limit = limit, .free = destroy };
	/* 4: the processor sleeps while it waits, instead of spinning. */
	if ((n = nv.create(&v->cuda, 4, device)))
		FAIL("the NVIDIA graphics card cannot be used (CUDA error %d)", n);
	/* The encoder makes it current by itself, on whichever thread that is. */
	cu_context gone;
	nv.pop(&gone);
	v->f.version = NV_ENCODE_API_FUNCTION_LIST_VER;
	if ((n = nv.instance(&v->f)))
		FAIL("the NVIDIA driver's encoder cannot be used (error %d)", n);
	NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS open = {
		.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER, .deviceType = NV_ENC_DEVICE_TYPE_CUDA, .device = v->cuda,
		.apiVersion = NVENCAPI_VERSION,
	};
	if ((n = v->f.nvEncOpenEncodeSessionEx(&open, &v->enc)))
		FAIL("the NVIDIA graphics card does not start another encoder (error %d)", n);

	GUID preset = c->thorough ? NV_ENC_PRESET_P5_GUID : NV_ENC_PRESET_P3_GUID;
	NV_ENC_PRESET_CONFIG pc = { .version = NV_ENC_PRESET_CONFIG_VER, .presetCfg = { .version = NV_ENC_CONFIG_VER } };
	if ((n = v->f.nvEncGetEncodePresetConfigEx(v->enc, NV_ENC_CODEC_H264_GUID, preset, NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY, &pc)))
		FAIL("the NVIDIA graphics card does not encode H.264 (error %d)", n);
	v->config = pc.presetCfg;
	v->config.version = NV_ENC_CONFIG_VER;
	v->config.profileGUID = NV_ENC_H264_PROFILE_HIGH_GUID;
	v->config.gopLength = NVENC_INFINITE_GOPLENGTH;
	v->config.frameIntervalP = 1;
	NV_ENC_RC_PARAMS *rc = &v->config.rcParams;
	rc->version = NV_ENC_RC_PARAMS_VER;
	/* Constant quality, within what the network takes. */
	rc->rateControlMode = NV_ENC_PARAMS_RC_VBR;
	rc->averageBitRate = 0;
	double quality = c->quality + 3;
	rc->targetQuality = (uint8_t)quality;
	rc->targetQualityLSB = (uint8_t)((quality - floor(quality)) * 256);
	rc->multiPass = NV_ENC_MULTI_PASS_DISABLED;
	rc->enableLookahead = 0;
	rc->zeroReorderDelay = 1;
	rc->enableAQ = 0;
	set_limit(v, c->max_kbps, c->buffer_kbit);
	NV_ENC_CONFIG_H264 *h = &v->config.encodeCodecConfig.h264Config;
	h->idrPeriod = NVENC_INFINITE_GOPLENGTH;
	h->maxNumRefFrames = 1;
	h->entropyCodingMode = NV_ENC_H264_ENTROPY_CODING_MODE_CABAC;
	h->disableSPSPPS = 0;
	h->repeatSPSPPS = 0;
	/* Several slices, because viewers without a decoder of their own take one per processor core. */
	h->sliceMode = 3;
	h->sliceModeData = 4;
	NV_ENC_CONFIG_H264_VUI_PARAMETERS *vui = &h->h264VUIParameters;
	vui->videoSignalTypePresentFlag = 1;
	vui->videoFormat = 5;
	vui->videoFullRangeFlag = 0;
	vui->colourDescriptionPresentFlag = 1;
	vui->colourPrimaries = NV_ENC_VUI_COLOR_PRIMARIES_BT709;
	vui->transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
	vui->colourMatrix = NV_ENC_VUI_MATRIX_COEFFS_BT709;
	vui->bitstreamRestrictionFlag = 1;
	v->init = (NV_ENC_INITIALIZE_PARAMS){
		.version = NV_ENC_INITIALIZE_PARAMS_VER, .encodeGUID = NV_ENC_CODEC_H264_GUID, .presetGUID = preset,
		.encodeWidth = c->width, .encodeHeight = c->height, .darWidth = c->width, .darHeight = c->height,
		.frameRateNum = c->fps, .frameRateDen = 1, .enablePTD = 1, .encodeConfig = &v->config,
		.tuningInfo = NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY,
	};
	if ((n = v->f.nvEncInitializeEncoder(v->enc, &v->init)))
		FAIL("the NVIDIA graphics card refuses %dx%d at %d FPS (error %d)", c->width, c->height, c->fps, n);
	v->bw = (c->width + 15) / 16;
	v->bh = (c->height + 15) / 16;
	NV_ENC_CREATE_INPUT_BUFFER blank = { .version = NV_ENC_CREATE_INPUT_BUFFER_VER, .width = v->bw * 16, .height = v->bh * 16,
					  .bufferFmt = NV_ENC_BUFFER_FORMAT_NV12 };
	NV_ENC_CREATE_BITSTREAM_BUFFER out = { .version = NV_ENC_CREATE_BITSTREAM_BUFFER_VER };
	for (int i = 0; i < SLIP_GPU_SLOTS; i++) {
		NV_ENC_CREATE_INPUT_BUFFER in = blank;
		if ((n = v->f.nvEncCreateInputBuffer(v->enc, &in)))
			FAIL("no memory on the NVIDIA graphics card (error %d)", n);
		v->input[i] = in.inputBuffer;
	}
	if ((n = v->f.nvEncCreateBitstreamBuffer(v->enc, &out)))
		FAIL("no memory on the NVIDIA graphics card (error %d)", n);
	v->output = out.bitstreamBuffer;
	v->out_size = 1 << 20;
	if (!(v->out = malloc(v->out_size)))
		FAIL("no memory");
	char name[100] = "";
	nv.name(name, sizeof(name) - 1, device);
	snprintf(v->base.name, sizeof(v->base.name), "NVENC, %s", name);
	return &v->base;
fail:
	if (v)
		destroy(&v->base);
	return NULL;
}
