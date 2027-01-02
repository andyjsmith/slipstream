/* A microphone for macOS: a plug-in for its audio server, which runs as a normal process, not in the kernel.
 *
 * It has two devices with one clock. The host plays what the viewer says into the first, which is hidden. Programs record the
 * same from the second, which is only there while the host plays. */
#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CoreFoundation.h>
#include <dispatch/dispatch.h>
#include <mach/mach_time.h>
#include <pthread.h>
#include <stdatomic.h>
#include <string.h>

enum { PLUGIN = kAudioObjectPlugInObject, FEED = 2, FEED_STREAM, MIC, MIC_STREAM };
#define RATE 48000.0
#define CHANNELS 2
/* How often the clock tells the time, in frames. */
#define PERIOD 16384
#define RING 65536

static AudioServerPlugInHostRef host;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static int running[2];
static _Atomic int active[2] = { 1, 1 };
static uint64_t start_ticks;
static double ticks_per_frame;
static _Atomic uint32_t references;
static float ring[RING * CHANNELS];
/* The frames in the ring are those from this far before to this one. */
static _Atomic int64_t written;

static int is_device(AudioObjectID o) { return o == FEED || o == MIC; }
static int is_stream(AudioObjectID o) { return o == FEED_STREAM || o == MIC_STREAM; }
static int index_of(AudioObjectID o) { return o >= MIC; }

static AudioStreamBasicDescription format(void)
{
	return (AudioStreamBasicDescription){ .mSampleRate = RATE, .mFormatID = kAudioFormatLinearPCM,
		.mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked,
		.mBytesPerPacket = 4 * CHANNELS, .mFramesPerPacket = 1, .mBytesPerFrame = 4 * CHANNELS, .mChannelsPerFrame = CHANNELS, .mBitsPerChannel = 32 };
}

/* ---- Properties ---- */

union value {
	UInt32 u32[4];
	Float64 f64;
	CFStringRef text;
	AudioObjectID ids[4];
	AudioStreamBasicDescription format;
	AudioStreamRangedDescription ranged;
	AudioValueRange range;
	AudioChannelLayout layout;
	char room[sizeof(AudioChannelLayout) + sizeof(AudioChannelDescription)];
};

/* Returns how many bytes the property has, or -1 if there is none. Texts belong to the caller. */
static int get(AudioObjectID o, const AudioObjectPropertyAddress *a, UInt32 question_size, const void *question, union value *v)
{
#define NUMBER(x) return v->u32[0] = (x), 4
#define TEXT(x) return v->text = CFSTR(x), CFRetain(v->text), (int)sizeof(CFStringRef)
	memset(v, 0, sizeof *v);
	int mic = index_of(o), scope_fits = a->mScope == kAudioObjectPropertyScopeGlobal || a->mScope == (mic ? kAudioObjectPropertyScopeInput : kAudioObjectPropertyScopeOutput);
	if (o == PLUGIN) {
		switch (a->mSelector) {
		case kAudioObjectPropertyBaseClass: NUMBER(kAudioObjectClassID);
		case kAudioObjectPropertyClass: NUMBER(kAudioPlugInClassID);
		case kAudioObjectPropertyOwner: NUMBER(kAudioObjectUnknown);
		case kAudioObjectPropertyManufacturer: TEXT("Slipstream");
		case kAudioPlugInPropertyResourceBundle: TEXT("");
		case kAudioObjectPropertyOwnedObjects:
		case kAudioPlugInPropertyDeviceList: {
			int n = 0;
			v->ids[n++] = FEED;
			pthread_mutex_lock(&lock);
			if (running[0])
				v->ids[n++] = MIC;
			pthread_mutex_unlock(&lock);
			return n * (int)sizeof(AudioObjectID);
		}
		case kAudioPlugInPropertyTranslateUIDToDevice: {
			if (question_size != sizeof(CFStringRef) || !question)
				return -1;
			CFStringRef uid = *(const CFStringRef *)question;
			NUMBER(uid && CFEqual(uid, CFSTR("slipstream-feed")) ? FEED : uid && CFEqual(uid, CFSTR("slipstream-microphone")) ? MIC : kAudioObjectUnknown);
		}
		}
	} else if (is_device(o)) {
		switch (a->mSelector) {
		case kAudioObjectPropertyBaseClass: NUMBER(kAudioObjectClassID);
		case kAudioObjectPropertyClass: NUMBER(kAudioDeviceClassID);
		case kAudioObjectPropertyOwner: NUMBER(PLUGIN);
		case kAudioObjectPropertyManufacturer: TEXT("Slipstream");
		case kAudioObjectPropertyName: if (mic) TEXT("Slipstream Microphone"); TEXT("Slipstream Microphone Feed");
		case kAudioDevicePropertyDeviceUID: if (mic) TEXT("slipstream-microphone"); TEXT("slipstream-feed");
		case kAudioDevicePropertyModelUID: TEXT("slipstream");
		case kAudioDevicePropertyTransportType: NUMBER(kAudioDeviceTransportTypeVirtual);
		case kAudioDevicePropertyRelatedDevices: NUMBER(o);
		case kAudioDevicePropertyClockDomain: NUMBER(0x511b);
		case kAudioDevicePropertyDeviceIsAlive: NUMBER(1);
		case kAudioDevicePropertyDeviceIsRunning: {
			pthread_mutex_lock(&lock);
			int on = running[mic] > 0;
			pthread_mutex_unlock(&lock);
			NUMBER(on);
		}
		case kAudioDevicePropertyDeviceCanBeDefaultDevice: NUMBER(mic && a->mScope == kAudioObjectPropertyScopeInput);
		case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice: NUMBER(0);
		case kAudioDevicePropertyLatency: NUMBER(0);
		case kAudioDevicePropertySafetyOffset: NUMBER(0);
		case kAudioDevicePropertyIsHidden: NUMBER(!mic);
		case kAudioDevicePropertyZeroTimeStampPeriod: NUMBER(PERIOD);
		case kAudioObjectPropertyOwnedObjects:
		case kAudioDevicePropertyStreams:
			v->ids[0] = o + 1;
			return scope_fits ? (int)sizeof(AudioObjectID) : 0;
		case kAudioObjectPropertyControlList: return 0;
		case kAudioDevicePropertyNominalSampleRate: return v->f64 = RATE, 8;
		case kAudioDevicePropertyAvailableNominalSampleRates: return v->range = (AudioValueRange){ RATE, RATE }, (int)sizeof v->range;
		case kAudioDevicePropertyPreferredChannelsForStereo: return v->u32[0] = 1, v->u32[1] = 2, 8;
		case kAudioDevicePropertyPreferredChannelLayout:
			v->layout.mChannelLayoutTag = kAudioChannelLayoutTag_Stereo;
			return (int)offsetof(AudioChannelLayout, mChannelDescriptions);
		}
	} else if (is_stream(o)) {
		switch (a->mSelector) {
		case kAudioObjectPropertyBaseClass: NUMBER(kAudioObjectClassID);
		case kAudioObjectPropertyClass: NUMBER(kAudioStreamClassID);
		case kAudioObjectPropertyOwner: NUMBER(o - 1);
		case kAudioObjectPropertyOwnedObjects: return 0;
		case kAudioStreamPropertyIsActive: NUMBER((UInt32)active[mic]);
		case kAudioStreamPropertyDirection: NUMBER((UInt32)mic);
		case kAudioStreamPropertyTerminalType: NUMBER(mic ? kAudioStreamTerminalTypeMicrophone : kAudioStreamTerminalTypeSpeaker);
		case kAudioStreamPropertyStartingChannel: NUMBER(1);
		case kAudioStreamPropertyLatency: NUMBER(0);
		case kAudioStreamPropertyVirtualFormat:
		case kAudioStreamPropertyPhysicalFormat: return v->format = format(), (int)sizeof v->format;
		case kAudioStreamPropertyAvailableVirtualFormats:
		case kAudioStreamPropertyAvailablePhysicalFormats:
			v->ranged = (AudioStreamRangedDescription){ format(), { RATE, RATE } };
			return (int)sizeof v->ranged;
		}
	}
	return -1;
#undef NUMBER
#undef TEXT
}

static int is_text(const AudioObjectPropertyAddress *a)
{
	switch (a->mSelector) {
	case kAudioObjectPropertyManufacturer: case kAudioObjectPropertyName: case kAudioPlugInPropertyResourceBundle:
	case kAudioDevicePropertyDeviceUID: case kAudioDevicePropertyModelUID: return 1;
	}
	return 0;
}

static OSStatus unknown(AudioObjectID o) { return o < PLUGIN || o > MIC_STREAM ? kAudioHardwareBadObjectError : kAudioHardwareUnknownPropertyError; }

static Boolean has_property(AudioServerPlugInDriverRef d, AudioObjectID o, pid_t client, const AudioObjectPropertyAddress *a)
{
	/* Without the question there is no answer, but the property is there. */
	if (o == PLUGIN && a->mSelector == kAudioPlugInPropertyTranslateUIDToDevice)
		return 1;
	union value v;
	int n = get(o, a, 0, NULL, &v);
	if (n > 0 && is_text(a))
		CFRelease(v.text);
	return n >= 0;
}

static OSStatus is_settable(AudioServerPlugInDriverRef d, AudioObjectID o, pid_t client, const AudioObjectPropertyAddress *a, Boolean *out)
{
	if (!has_property(d, o, client, a))
		return unknown(o);
	*out = is_stream(o) && (a->mSelector == kAudioStreamPropertyIsActive || a->mSelector == kAudioStreamPropertyVirtualFormat || a->mSelector == kAudioStreamPropertyPhysicalFormat);
	*out |= is_device(o) && a->mSelector == kAudioDevicePropertyNominalSampleRate;
	return 0;
}

static OSStatus property_size(AudioServerPlugInDriverRef d, AudioObjectID o, pid_t client, const AudioObjectPropertyAddress *a, UInt32 qn, const void *q, UInt32 *out)
{
	union value v;
	if (o == PLUGIN && a->mSelector == kAudioPlugInPropertyTranslateUIDToDevice)
		return *out = sizeof(AudioObjectID), 0;
	int n = get(o, a, qn, q, &v);
	if (n < 0)
		return unknown(o);
	if (n && is_text(a))
		CFRelease(v.text);
	*out = (UInt32)n;
	return 0;
}

static OSStatus property(AudioServerPlugInDriverRef d, AudioObjectID o, pid_t client, const AudioObjectPropertyAddress *a, UInt32 qn, const void *q, UInt32 room, UInt32 *size, void *out)
{
	union value v;
	int n = get(o, a, qn, q, &v);
	if (n < 0)
		return unknown(o);
	int list = a->mSelector == kAudioObjectPropertyOwnedObjects || a->mSelector == kAudioPlugInPropertyDeviceList || a->mSelector == kAudioDevicePropertyStreams;
	/* Of a list, as much as fits. */
	if ((UInt32)n > room && list)
		n = (int)(room / sizeof(AudioObjectID) * sizeof(AudioObjectID));
	if ((UInt32)n > room) {
		if (is_text(a))
			CFRelease(v.text);
		return kAudioHardwareBadPropertySizeError;
	}
	memcpy(out, &v, (size_t)n);
	*size = (UInt32)n;
	return 0;
}

static OSStatus set_property(AudioServerPlugInDriverRef d, AudioObjectID o, pid_t client, const AudioObjectPropertyAddress *a, UInt32 qn, const void *q, UInt32 n, const void *in)
{
	Boolean ok = 0;
	OSStatus r = is_settable(d, o, client, a, &ok);
	if (r)
		return r;
	if (!ok)
		return kAudioHardwareUnsupportedOperationError;
	if (a->mSelector == kAudioStreamPropertyIsActive) {
		if (n != 4)
			return kAudioHardwareBadPropertySizeError;
		active[index_of(o)] = *(const UInt32 *)in != 0;
	} else if (a->mSelector == kAudioDevicePropertyNominalSampleRate) {
		if (n != 8)
			return kAudioHardwareBadPropertySizeError;
		if (*(const Float64 *)in != RATE)
			return kAudioHardwareIllegalOperationError;
	} else {
		const AudioStreamBasicDescription *f = in;
		if (n != sizeof *f)
			return kAudioHardwareBadPropertySizeError;
		if (f->mSampleRate != RATE || f->mFormatID != kAudioFormatLinearPCM || f->mChannelsPerFrame != CHANNELS || f->mBitsPerChannel != 32)
			return kAudioDeviceUnsupportedFormatError;
	}
	return 0;
}

/* ---- Sound ---- */

static void devices_changed(void)
{
	/* Not from within a call of the server. */
	dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
		const AudioObjectPropertyAddress a[] = {
			{ kAudioPlugInPropertyDeviceList, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain },
			{ kAudioObjectPropertyOwnedObjects, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain },
		};
		host->PropertiesChanged(host, PLUGIN, 2, a);
	});
}

static OSStatus run(AudioObjectID o, int by)
{
	if (!is_device(o))
		return kAudioHardwareBadObjectError;
	int i = index_of(o), changed;
	pthread_mutex_lock(&lock);
	int before = running[i];
	running[i] = before + by > 0 ? before + by : 0;
	changed = !before != !running[i];
	if (changed && i == 0)
		written = 0;
	pthread_mutex_unlock(&lock);
	if (changed && i == 0)
		devices_changed();
	return 0;
}

static OSStatus start_io(AudioServerPlugInDriverRef d, AudioObjectID o, UInt32 client) { return run(o, 1); }
static OSStatus stop_io(AudioServerPlugInDriverRef d, AudioObjectID o, UInt32 client) { return run(o, -1); }

/* One clock for both, which runs from the start of the server. */
static OSStatus time_stamp(AudioServerPlugInDriverRef d, AudioObjectID o, UInt32 client, Float64 *sample, UInt64 *ticks, UInt64 *seed)
{
	if (!is_device(o))
		return kAudioHardwareBadObjectError;
	uint64_t periods = (uint64_t)((double)(mach_absolute_time() - start_ticks) / ticks_per_frame / PERIOD);
	*sample = (double)(periods * PERIOD);
	*ticks = start_ticks + (uint64_t)((double)(periods * PERIOD) * ticks_per_frame);
	*seed = 1;
	return 0;
}

static OSStatus will_do(AudioServerPlugInDriverRef d, AudioObjectID o, UInt32 client, UInt32 what, Boolean *yes, Boolean *in_place)
{
	*yes = o == MIC ? what == kAudioServerPlugInIOOperationReadInput : what == kAudioServerPlugInIOOperationWriteMix;
	*in_place = 1;
	return is_device(o) ? 0 : kAudioHardwareBadObjectError;
}

static OSStatus begin_end(AudioServerPlugInDriverRef d, AudioObjectID o, UInt32 client, UInt32 what, UInt32 frames, const AudioServerPlugInIOCycleInfo *c) { return 0; }

static OSStatus io(AudioServerPlugInDriverRef d, AudioObjectID o, AudioObjectID stream, UInt32 client, UInt32 what, UInt32 frames, const AudioServerPlugInIOCycleInfo *c, void *data, void *second)
{
	float *s = data;
	if (o == FEED && what == kAudioServerPlugInIOOperationWriteMix) {
		int64_t at = (int64_t)c->mOutputTime.mSampleTime;
		for (UInt32 i = 0; i < frames; i++)
			memcpy(&ring[((at + i) & (RING - 1)) * CHANNELS], &s[i * CHANNELS], 4 * CHANNELS);
		written = at + frames;
	} else if (o == MIC && what == kAudioServerPlugInIOOperationReadInput) {
		int64_t at = (int64_t)c->mInputTime.mSampleTime, end = written;
		for (UInt32 i = 0; i < frames; i++) {
			int64_t n = at + i;
			/* Otherwise old words would come again when the host stops. */
			if (n < 0 || n >= end || n < end - RING / 2)
				memset(&s[i * CHANNELS], 0, 4 * CHANNELS);
			else
				memcpy(&s[i * CHANNELS], &ring[(n & (RING - 1)) * CHANNELS], 4 * CHANNELS);
		}
	}
	return 0;
}

/* ---- The plug-in ---- */

static OSStatus initialize(AudioServerPlugInDriverRef d, AudioServerPlugInHostRef h)
{
	mach_timebase_info_data_t t;
	mach_timebase_info(&t);
	host = h;
	ticks_per_frame = 1e9 * t.denom / t.numer / RATE;
	start_ticks = mach_absolute_time();
	return 0;
}

static OSStatus no_device(AudioServerPlugInDriverRef d, CFDictionaryRef about, const AudioServerPlugInClientInfo *c, AudioObjectID *out) { return kAudioHardwareUnsupportedOperationError; }
static OSStatus no_destroy(AudioServerPlugInDriverRef d, AudioObjectID o) { return kAudioHardwareUnsupportedOperationError; }
static OSStatus client(AudioServerPlugInDriverRef d, AudioObjectID o, const AudioServerPlugInClientInfo *c) { return 0; }
static OSStatus configuration(AudioServerPlugInDriverRef d, AudioObjectID o, UInt64 action, void *info) { return 0; }

static HRESULT query(void *d, REFIID id, LPVOID *out);
static ULONG add(void *d) { return ++references; }
static ULONG release(void *d) { return --references; }

static AudioServerPlugInDriverInterface methods = {
	NULL, query, add, release, initialize, no_device, no_destroy, client, client, configuration, configuration, has_property, is_settable,
	property_size, property, set_property, start_io, stop_io, time_stamp, will_do, begin_end, io, begin_end,
};
static AudioServerPlugInDriverInterface *driver = &methods;

static HRESULT query(void *d, REFIID id, LPVOID *out)
{
	CFUUIDRef wanted = CFUUIDCreateFromUUIDBytes(NULL, id);
	int ok = CFEqual(wanted, IUnknownUUID) || CFEqual(wanted, kAudioServerPlugInDriverInterfaceUUID);
	CFRelease(wanted);
	if (!ok)
		return E_NOINTERFACE;
	add(d);
	*out = &driver;
	return 0;
}

__attribute__((visibility("default"))) void *slipstream_microphone(CFAllocatorRef a, CFUUIDRef type)
{
	return CFEqual(type, kAudioServerPlugInTypeUUID) ? &driver : NULL;
}
