/* H.264 on Intel graphics cards on Windows, through Media Foundation. Its libraries are loaded only when they are there:
 * some editions of Windows come without them. */
#define COBJMACROS
#define INITGUID
#include "gpu.h"
#include <windows.h>
#include <d3d11_4.h>
#include <dxgi.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mferror.h>
#include <mftransform.h>
#include <oleauto.h>
#include <strmif.h>
#include <codecapi.h>
#include <math.h>
#include <stdlib.h>

#define INTEL 0x8086
/* If it takes longer than this, it is not coming back. */
#define PATIENCE_MS 2000

/* For C, the headers have only the numbers. */
#define FROM(...) FROM_ALL(__VA_ARGS__)
#define FROM_ALL(a, b, c, ...) { a, b, c, { __VA_ARGS__ } }
static const GUID codec_api = { 0x901db4c7, 0x31ce, 0x41a2, { 0x85, 0xdc, 0x8f, 0xa0, 0xbf, 0x41, 0xb8, 0xda } };
static const GUID low_latency = FROM(STATIC_CODECAPI_AVLowLatencyMode);
static const GUID rate_control = FROM(STATIC_CODECAPI_AVEncCommonRateControlMode);
static const GUID mean_rate = FROM(STATIC_CODECAPI_AVEncCommonMeanBitRate);
static const GUID max_rate = FROM(STATIC_CODECAPI_AVEncCommonMaxBitRate);
static const GUID buffer_size = FROM(STATIC_CODECAPI_AVEncCommonBufferSize);
static const GUID min_qp = FROM(STATIC_CODECAPI_AVEncVideoMinQP);
static const GUID effort = FROM(STATIC_CODECAPI_AVEncCommonQualityVsSpeed);
static const GUID gop_size = FROM(STATIC_CODECAPI_AVEncMPVGOPSize);
static const GUID b_pictures = FROM(STATIC_CODECAPI_AVEncMPVDefaultBPictureCount);
static const GUID references = FROM(STATIC_CODECAPI_AVEncVideoMaxNumRefFrame);
static const GUID cabac = FROM(STATIC_CODECAPI_AVEncH264CABACEnable);
static const GUID slice_mode = FROM(STATIC_CODECAPI_AVEncSliceControlMode);
static const GUID slice_size = FROM(STATIC_CODECAPI_AVEncSliceControlSize);
static const GUID force_key = FROM(STATIC_CODECAPI_AVEncVideoForceKeyFrame);

#define FUNCTIONS(X)                                                                                                   \
	X(plat, MFStartup) X(plat, MFCreateMediaType) X(plat, MFCreateSample) X(plat, MFCreateDXGIDeviceManager)       \
	X(plat, MFCreateDXGISurfaceBuffer) X(plat, MFTEnumEx) X(d3d, D3D11CreateDevice) X(dxgi, CreateDXGIFactory1)

static struct {
#define X(lib, f) __typeof__(&f) f;
	FUNCTIONS(X)
#undef X
	int ready;
} mf;

static int load(void)
{
	if (mf.ready)
		return mf.ready > 0;
#define OPEN(name) LoadLibraryExA(name, NULL, LOAD_LIBRARY_SEARCH_SYSTEM32)
	HMODULE plat = OPEN("mfplat.dll"), d3d = OPEN("d3d11.dll"), dxgi = OPEN("dxgi.dll");
#undef OPEN
	int ok = plat && d3d && dxgi;
#define X(lib, f) ok = ok && (mf.f = (__typeof__(&f))(void *)GetProcAddress(lib, #f));
	FUNCTIONS(X)
#undef X
	CO_MTA_USAGE_COOKIE forever;
	ok = ok && !CoIncrementMTAUsage(&forever) && !mf.MFStartup(MF_VERSION, MFSTARTUP_LITE);
	mf.ready = ok ? 1 : -1;
	return ok;
}

/* The encoder tells by events when it wants a picture and when it has encoded one. They arrive here, on threads of the system.
 * This is counted, because the system may hold it a little longer than the encoder lives. */
struct events {
	IMFAsyncCallback base;
	LONG refs;
	IMFMediaEventGenerator *from;
	SRWLOCK lock;
	CONDITION_VARIABLE more;
	int wants, has, failed;
};

static HRESULT STDMETHODCALLTYPE ev_query(IMFAsyncCallback *c, REFIID id, void **out)
{
	if (!IsEqualGUID(id, &IID_IUnknown) && !IsEqualGUID(id, &IID_IMFAsyncCallback)) {
		*out = NULL;
		return E_NOINTERFACE;
	}
	InterlockedIncrement(&((struct events *)c)->refs);
	*out = c;
	return S_OK;
}

static ULONG STDMETHODCALLTYPE ev_ref(IMFAsyncCallback *c)
{
	return InterlockedIncrement(&((struct events *)c)->refs);
}

static ULONG STDMETHODCALLTYPE ev_release(IMFAsyncCallback *c)
{
	struct events *e = (struct events *)c;
	ULONG n = InterlockedDecrement(&e->refs);
	if (!n) {
		IMFMediaEventGenerator_Release(e->from);
		free(e);
	}
	return n;
}

static HRESULT STDMETHODCALLTYPE ev_how(IMFAsyncCallback *c, DWORD *flags, DWORD *queue)
{
	(void)c, (void)flags, (void)queue;
	return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE ev_invoke(IMFAsyncCallback *c, IMFAsyncResult *result)
{
	struct events *e = (struct events *)c;
	IMFMediaEvent *event = NULL;
	MediaEventType type = MEUnknown;
	HRESULT status = E_FAIL, r = IMFMediaEventGenerator_EndGetEvent(e->from, result, &event);
	if (SUCCEEDED(r)) {
		IMFMediaEvent_GetType(event, &type);
		IMFMediaEvent_GetStatus(event, &status);
		IMFMediaEvent_Release(event);
	}
	AcquireSRWLockExclusive(&e->lock);
	e->wants += type == METransformNeedInput;
	e->has += type == METransformHaveOutput;
	e->failed |= FAILED(r) || FAILED(status) || type == MEError;
	int go_on = !e->failed;
	ReleaseSRWLockExclusive(&e->lock);
	if (go_on && FAILED(IMFMediaEventGenerator_BeginGetEvent(e->from, c, NULL))) {
		AcquireSRWLockExclusive(&e->lock);
		e->failed = 1;
		ReleaseSRWLockExclusive(&e->lock);
	}
	WakeAllConditionVariable(&e->more);
	return S_OK;
}

static IMFAsyncCallbackVtbl ev_table = { ev_query, ev_ref, ev_release, ev_how, ev_invoke };

/* Waits for one of these events. */
static int take(struct events *e, int *which)
{
	ULONGLONG until = GetTickCount64() + PATIENCE_MS;
	AcquireSRWLockExclusive(&e->lock);
	while (!*which && !e->failed) {
		ULONGLONG now = GetTickCount64();
		if (now >= until || !SleepConditionVariableSRW(&e->more, &e->lock, (DWORD)(until - now), 0))
			break;
	}
	int got = *which > 0 && !e->failed;
	*which -= got;
	ReleaseSRWLockExclusive(&e->lock);
	return got ? 0 : -1;
}

struct mfenc {
	struct slip_gpu base;
	ID3D11Device *device;
	ID3D11DeviceContext *context;
	IMFDXGIDeviceManager *manager;
	IMFActivate *activate;
	IMFTransform *enc;
	ICodecAPI *api;
	struct events *events;
	/* Written by the processor, and what the encoder reads. */
	ID3D11Texture2D *staging[SLIP_GPU_SLOTS], *input[SLIP_GPU_SLOTS];
	int bw, bh, fps, max_kbps, buffer_kbit, wanted_kbit, room_for, started;
	LONGLONG frame;
	uint8_t *out;
	size_t out_size;
};

static HRESULT set(struct mfenc *v, const GUID *what, uint32_t n)
{
	VARIANT value = { .vt = VT_UI4, .ulVal = n };
	return ICodecAPI_SetValue(v->api, what, &value);
}

/* The settings are bits in 32 bits. */
static uint32_t bits(double kbit)
{
	return (uint32_t)fmin(kbit * 1000, 2e9);
}

static HRESULT set_bool(struct mfenc *v, const GUID *what, int on)
{
	VARIANT value = { .vt = VT_BOOL, .boolVal = on ? VARIANT_TRUE : VARIANT_FALSE };
	return ICodecAPI_SetValue(v->api, what, &value);
}

/* How large a single picture may get, and how far the rate may rise from here. The encoder answers a change of either with a
 * keyframe, but not one of the rate itself, so this has to last for a while. With far more room than this for the rate, it uses
 * only half of what it gets. */
static void set_room(struct mfenc *v)
{
	if (v->wanted_kbit == v->buffer_kbit && v->max_kbps == v->room_for)
		return;
	set(v, &buffer_size, bits(v->wanted_kbit));
	set(v, &max_rate, bits(v->max_kbps * 4.0));
	v->buffer_kbit = v->wanted_kbit;
	v->room_for = v->max_kbps;
}

static int upload(struct slip_gpu *g, int slot, const uint8_t *y, const uint8_t *uv, int pitch, const uint8_t *unchanged)
{
	struct mfenc *v = (struct mfenc *)g;
	(void)unchanged;
	D3D11_MAPPED_SUBRESOURCE in;
	if (ID3D11DeviceContext_Map(v->context, (ID3D11Resource *)v->staging[slot], 0, D3D11_MAP_WRITE, 0, &in))
		return -1;
	uint8_t *to = in.pData;
	for (int i = 0; i < v->bh * 16; i++)
		memcpy(to + (size_t)i * in.RowPitch, y + (size_t)i * pitch, v->bw * 16);
	to += (size_t)in.RowPitch * v->bh * 16;
	for (int i = 0; i < v->bh * 8; i++)
		memcpy(to + (size_t)i * in.RowPitch, uv + (size_t)i * pitch, v->bw * 16);
	ID3D11DeviceContext_Unmap(v->context, (ID3D11Resource *)v->staging[slot], 0);
	ID3D11DeviceContext_CopyResource(v->context, (ID3D11Resource *)v->input[slot], (ID3D11Resource *)v->staging[slot]);
	ID3D11DeviceContext_Flush(v->context);
	return 0;
}

/* Whether there is a keyframe in it. */
static int has_key(const uint8_t *p, size_t n)
{
	for (size_t i = 0; i + 3 < n; i++)
		if (!p[i] && !p[i + 1] && p[i + 2] == 1 && (p[i + 3] & 31) == 5)
			return 1;
	return 0;
}

static int hand_over(struct mfenc *v, int slot)
{
	IMFSample *s = NULL;
	IMFMediaBuffer *b = NULL;
	IMF2DBuffer *flat = NULL;
	DWORD size = 0;
	HRESULT r = mf.MFCreateDXGISurfaceBuffer(&IID_ID3D11Texture2D, (IUnknown *)v->input[slot], 0, FALSE, &b);
	/* Its length starts as 0, which some encoders take at its word. */
	if (SUCCEEDED(r) && SUCCEEDED(r = IMFMediaBuffer_QueryInterface(b, &IID_IMF2DBuffer, (void **)&flat)) &&
	    SUCCEEDED(r = IMF2DBuffer_GetContiguousLength(flat, &size)))
		r = IMFMediaBuffer_SetCurrentLength(b, size);
	if (SUCCEEDED(r) && SUCCEEDED(r = mf.MFCreateSample(&s)) && SUCCEEDED(r = IMFSample_AddBuffer(s, b))) {
		IMFSample_SetSampleTime(s, v->frame * 10000000 / v->fps);
		IMFSample_SetSampleDuration(s, 10000000 / v->fps);
		r = IMFTransform_ProcessInput(v->enc, 0, s, 0);
	}
	if (flat)
		IMF2DBuffer_Release(flat);
	if (b)
		IMFMediaBuffer_Release(b);
	if (s)
		IMFSample_Release(s);
	return SUCCEEDED(r) ? 0 : -1;
}

static int encode(struct slip_gpu *g, int slot, int force, const uint8_t **out, int *key)
{
	struct mfenc *v = (struct mfenc *)g;
	if (take(v->events, &v->events->wants))
		return -1;
	if (force && v->started) {
		set_room(v);
		if (FAILED(set(v, &force_key, 1)))
			return -2;
	}
	if (hand_over(v, slot))
		return -3;
	v->started = 1;
	v->frame++;
	long n = 0;
	for (int again = 0; !n; again++) {
		if (again > 2 || take(v->events, &v->events->has))
			return -4;
		MFT_OUTPUT_DATA_BUFFER o = { 0 };
		DWORD status = 0;
		HRESULT r = IMFTransform_ProcessOutput(v->enc, 0, 1, &o, &status);
		if (o.pEvents)
			IMFCollection_Release(o.pEvents);
		if (r == MF_E_TRANSFORM_STREAM_CHANGE) {
			/* It has made up its mind about the details. */
			IMFMediaType *t = NULL;
			if (SUCCEEDED(IMFTransform_GetOutputAvailableType(v->enc, 0, 0, &t))) {
				IMFTransform_SetOutputType(v->enc, 0, t, 0);
				IMFMediaType_Release(t);
			}
		}
		IMFMediaBuffer *b = NULL;
		if (o.pSample) {
			uint8_t *data;
			DWORD size;
			if (SUCCEEDED(r) && SUCCEEDED(IMFSample_ConvertToContiguousBuffer(o.pSample, &b)) &&
			    SUCCEEDED(IMFMediaBuffer_Lock(b, &data, NULL, &size))) {
				if (size > v->out_size) {
					uint8_t *more = realloc(v->out, (size_t)size * 2);
					if (more) {
						v->out = more;
						v->out_size = (size_t)size * 2;
					}
				}
				if (size <= v->out_size) {
					memcpy(v->out, data, size);
					n = size;
				}
				IMFMediaBuffer_Unlock(b);
			}
			if (b)
				IMFMediaBuffer_Release(b);
			IMFSample_Release(o.pSample);
		}
		if (FAILED(r) && r != MF_E_TRANSFORM_STREAM_CHANGE)
			return -5;
	}
	*out = v->out;
	*key = has_key(v->out, n);
	return (int)n;
}

static int limit(struct slip_gpu *g, int max_kbps, int buffer_kbit)
{
	struct mfenc *v = (struct mfenc *)g;
	int same = max_kbps == v->max_kbps;
	v->wanted_kbit = buffer_kbit;
	v->max_kbps = max_kbps;
	if (buffer_kbit > v->buffer_kbit * 3.0 || buffer_kbit < v->buffer_kbit / 3.0 || max_kbps > v->room_for * 4.0)
		set_room(v);
	return same ? 0 : (int)set(v, &mean_rate, bits(max_kbps));
}

static void destroy(struct slip_gpu *g)
{
	struct mfenc *v = (struct mfenc *)g;
	if (v->enc) {
		IMFTransform_ProcessMessage(v->enc, MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
		IMFTransform_ProcessMessage(v->enc, MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
	}
	if (v->api)
		ICodecAPI_Release(v->api);
	/* Ends the events. */
	if (v->activate)
		IMFActivate_ShutdownObject(v->activate);
	if (v->events)
		IMFAsyncCallback_Release(&v->events->base);
	if (v->enc)
		IMFTransform_Release(v->enc);
	if (v->activate)
		IMFActivate_Release(v->activate);
	for (int i = 0; i < SLIP_GPU_SLOTS; i++) {
		if (v->staging[i])
			ID3D11Texture2D_Release(v->staging[i]);
		if (v->input[i])
			ID3D11Texture2D_Release(v->input[i]);
	}
	if (v->manager)
		IMFDXGIDeviceManager_Release(v->manager);
	if (v->context)
		ID3D11DeviceContext_Release(v->context);
	if (v->device)
		ID3D11Device_Release(v->device);
	free(v->out);
	free(v);
}

/* Opens Intel's graphics card, even if another one drives the display. */
static HRESULT open_card(struct mfenc *v, char *name, size_t size)
{
	IDXGIFactory1 *factory = NULL;
	IDXGIAdapter1 *card = NULL;
	HRESULT r = mf.CreateDXGIFactory1(&IID_IDXGIFactory1, (void **)&factory);
	if (FAILED(r))
		return r;
	r = DXGI_ERROR_NOT_FOUND;
	for (UINT i = 0; !v->device && SUCCEEDED(IDXGIFactory1_EnumAdapters1(factory, i, &card)); i++) {
		DXGI_ADAPTER_DESC1 d;
		if (SUCCEEDED(IDXGIAdapter1_GetDesc1(card, &d)) && d.VendorId == INTEL && !(d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE)) {
			r = mf.D3D11CreateDevice((IDXGIAdapter *)card, D3D_DRIVER_TYPE_UNKNOWN, NULL,
						 D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT, NULL, 0, D3D11_SDK_VERSION,
						 &v->device, NULL, &v->context);
			if (!WideCharToMultiByte(CP_UTF8, 0, d.Description, -1, name, (int)size, NULL, NULL))
				snprintf(name, size, "Intel");
		}
		IDXGIAdapter1_Release(card);
	}
	IDXGIFactory1_Release(factory);
	return r;
}

/* Finds its encoder. */
static HRESULT find_encoder(struct mfenc *v)
{
	MFT_REGISTER_TYPE_INFO from = { MFMediaType_Video, MFVideoFormat_NV12 }, to = { MFMediaType_Video, MFVideoFormat_H264 };
	IMFActivate **all = NULL;
	UINT32 n = 0;
	HRESULT r = mf.MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, &from, &to, &all, &n);
	if (FAILED(r))
		return r;
	r = MF_E_TOPO_CODEC_NOT_FOUND;
	for (UINT32 i = 0; i < n; i++) {
		WCHAR vendor[32] = L"";
		IMFActivate_GetString(all[i], &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute, vendor, 32, NULL);
		if (!v->enc && !wcscmp(vendor, L"VEN_8086") && SUCCEEDED(r = IMFActivate_ActivateObject(all[i], &IID_IMFTransform, (void **)&v->enc)))
			v->activate = all[i];
		else
			IMFActivate_Release(all[i]);
	}
	CoTaskMemFree(all);
	return v->enc ? S_OK : r;
}

static HRESULT start_events(struct mfenc *v)
{
	struct events *e = calloc(1, sizeof(*e));
	if (!e)
		return E_OUTOFMEMORY;
	HRESULT r = IMFTransform_QueryInterface(v->enc, &IID_IMFMediaEventGenerator, (void **)&e->from);
	if (FAILED(r)) {
		free(e);
		return r;
	}
	e->base.lpVtbl = &ev_table;
	e->refs = 1;
	v->events = e;
	return IMFMediaEventGenerator_BeginGetEvent(e->from, &e->base, NULL);
}

static HRESULT set_type(struct mfenc *v, const struct slip_encoder_config *c, int is_output)
{
	IMFMediaType *t;
	HRESULT r = mf.MFCreateMediaType(&t);
	if (FAILED(r))
		return r;
	IMFMediaType_SetGUID(t, &MF_MT_MAJOR_TYPE, &MFMediaType_Video);
	IMFMediaType_SetGUID(t, &MF_MT_SUBTYPE, is_output ? &MFVideoFormat_H264 : &MFVideoFormat_NV12);
	IMFMediaType_SetUINT64(t, &MF_MT_FRAME_SIZE, (UINT64)c->width << 32 | (UINT32)c->height);
	IMFMediaType_SetUINT64(t, &MF_MT_FRAME_RATE, (UINT64)c->fps << 32 | 1);
	IMFMediaType_SetUINT64(t, &MF_MT_PIXEL_ASPECT_RATIO, (UINT64)1 << 32 | 1);
	IMFMediaType_SetUINT32(t, &MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive);
	IMFMediaType_SetUINT32(t, &MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709);
	IMFMediaType_SetUINT32(t, &MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709);
	IMFMediaType_SetUINT32(t, &MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709);
	IMFMediaType_SetUINT32(t, &MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235);
	if (is_output) {
		IMFMediaType_SetUINT32(t, &MF_MT_AVG_BITRATE, bits(c->max_kbps));
		IMFMediaType_SetUINT32(t, &MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High);
		r = IMFTransform_SetOutputType(v->enc, 0, t, 0);
	} else {
		r = IMFTransform_SetInputType(v->enc, 0, t, 0);
	}
	IMFMediaType_Release(t);
	return r;
}

struct slip_gpu *slip_mf_new(const struct slip_encoder_config *c, char *why)
{
	struct mfenc *v = NULL;
	char name[100] = "";
	HRESULT r;
	if (!load())
		FAIL("this edition of Windows has no Media Foundation");
	if ((c->width | c->height) & 1)
		FAIL("%dx%d has an odd side", c->width, c->height);
	if (!(v = calloc(1, sizeof(*v))))
		FAIL("no memory");
	v->base = (struct slip_gpu){ .upload = upload, .encode = encode, .limit = limit, .free = destroy };
	v->bw = (c->width + 15) / 16;
	v->bh = (c->height + 15) / 16;
	v->fps = c->fps;
	if (FAILED(r = open_card(v, name, sizeof(name))))
		FAIL("there is no Intel graphics card (error %lx)", (unsigned long)r);
	/* One thread uploads while another encodes, and the encoder has threads of its own. */
	ID3D11Multithread *guard;
	if (FAILED(r = ID3D11DeviceContext_QueryInterface(v->context, &IID_ID3D11Multithread, (void **)&guard)))
		FAIL("the Intel driver is too old (error %lx)", (unsigned long)r);
	ID3D11Multithread_SetMultithreadProtected(guard, TRUE);
	ID3D11Multithread_Release(guard);
	if (FAILED(r = find_encoder(v)))
		FAIL("the Intel driver has no H.264 encoder (error %lx)", (unsigned long)r);
	IMFAttributes *about;
	UINT token, async = 0;
	if (FAILED(r = IMFTransform_GetAttributes(v->enc, &about)))
		FAIL("Intel's encoder says nothing about itself (error %lx)", (unsigned long)r);
	IMFAttributes_GetUINT32(about, &MF_TRANSFORM_ASYNC, &async);
	IMFAttributes_SetUINT32(about, &MF_TRANSFORM_ASYNC_UNLOCK, TRUE);
	IMFAttributes_SetUINT32(about, &MF_LOW_LATENCY, TRUE);
	IMFAttributes_Release(about);
	if (!async)
		FAIL("Intel's encoder does not work as others do");
	if (FAILED(r = mf.MFCreateDXGIDeviceManager(&token, &v->manager)) ||
	    FAILED(r = IMFDXGIDeviceManager_ResetDevice(v->manager, (IUnknown *)v->device, token)) ||
	    FAILED(r = IMFTransform_ProcessMessage(v->enc, MFT_MESSAGE_SET_D3D_MANAGER, (ULONG_PTR)v->manager)) ||
	    FAILED(r = IMFTransform_QueryInterface(v->enc, &codec_api, (void **)&v->api)))
		FAIL("Intel's encoder does not take the graphics card (error %lx)", (unsigned long)r);

	/* Aims for all the bandwidth there is, but with no more quality than asked for. So the quality is constant until the
	 * network cannot take it. */
	HRESULT rc = set(v, &rate_control, eAVEncCommonRateControlMode_LowDelayVBR), floor_qp = set(v, &min_qp, (uint32_t)lroundf(c->quality) + 3);
	if (FAILED(rc))
		rc = set(v, &rate_control, eAVEncCommonRateControlMode_PeakConstrainedVBR);
	if (FAILED(rc) || FAILED(floor_qp))
		FAIL("Intel's driver is too old: it cannot limit quality and bandwidth at once (error %lx)", (unsigned long)(FAILED(rc) ? rc : floor_qp));
	set_bool(v, &low_latency, 1);
	/* On an Iris Plus G7, 75 needed less than half the bandwidth of 50 for a dragged window, for 1.5 ms more at 1080p. On
	 * larger screens, that time is better spent on more pictures. */
	set(v, &effort, c->thorough ? 100 : (int64_t)c->width * c->height <= 2560 * 1600 ? 75 : 50);
	set(v, &gop_size, 0xffffffff);
	set(v, &b_pictures, 0);
	set(v, &references, 1);
	set_bool(v, &cabac, 1);
	/* Several slices, because viewers without a decoder of their own take one per processor core. 2: in rows of blocks. */
	set(v, &slice_mode, 2);
	set(v, &slice_size, (v->bh + 3) / 4);
	limit(&v->base, c->max_kbps, c->buffer_kbit);
	if (FAILED(r = set_type(v, c, 1)) || FAILED(r = set_type(v, c, 0)))
		FAIL("Intel's encoder refuses %dx%d at %d FPS (error %lx)", c->width, c->height, c->fps, (unsigned long)r);
	MFT_OUTPUT_STREAM_INFO info = { 0 };
	IMFTransform_GetOutputStreamInfo(v->enc, 0, &info);
	if (!(info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES)))
		FAIL("Intel's encoder wants memory from us");

	D3D11_TEXTURE2D_DESC d = {
		.Width = v->bw * 16, .Height = v->bh * 16, .MipLevels = 1, .ArraySize = 1, .Format = DXGI_FORMAT_NV12, .SampleDesc = { 1, 0 },
		.Usage = D3D11_USAGE_DEFAULT, .BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_VIDEO_ENCODER,
	};
	for (int i = 0; i < SLIP_GPU_SLOTS; i++) {
		D3D11_TEXTURE2D_DESC s = d;
		s.Usage = D3D11_USAGE_STAGING;
		s.BindFlags = 0;
		s.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
		if (FAILED(r = ID3D11Device_CreateTexture2D(v->device, &d, NULL, &v->input[i])) ||
		    FAILED(r = ID3D11Device_CreateTexture2D(v->device, &s, NULL, &v->staging[i])))
			FAIL("no memory on the Intel graphics card (error %lx)", (unsigned long)r);
	}
	v->out_size = 1 << 20;
	if (!(v->out = malloc(v->out_size)))
		FAIL("no memory");
	if (FAILED(r = start_events(v)) || FAILED(r = IMFTransform_ProcessMessage(v->enc, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)) ||
	    FAILED(r = IMFTransform_ProcessMessage(v->enc, MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)))
		FAIL("Intel's encoder does not start (error %lx)", (unsigned long)r);
	snprintf(v->base.name, sizeof(v->base.name), "Media Foundation, %s", name);
	return &v->base;
fail:
	if (v)
		destroy(&v->base);
	return NULL;
}
