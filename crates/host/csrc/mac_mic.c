/* Plays the viewer's microphone into our driver, see mac_driver.c. */
#include "mac.h"
#include <CoreAudio/CoreAudio.h>
#include <CoreFoundation/CoreFoundation.h>
#include <unistd.h>

static AudioObjectID device(CFStringRef uid)
{
	AudioObjectPropertyAddress a = { kAudioHardwarePropertyTranslateUIDToDevice, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain };
	AudioObjectID id = kAudioObjectUnknown;
	UInt32 n = sizeof id;
	return AudioObjectGetPropertyData(kAudioObjectSystemObject, &a, sizeof uid, &uid, &n, &id) ? kAudioObjectUnknown : id;
}

static int is_set(AudioObjectID o, AudioObjectPropertySelector what)
{
	AudioObjectPropertyAddress a = { what, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain };
	UInt32 on = 0, n = sizeof on;
	return o != kAudioObjectUnknown && !AudioObjectGetPropertyData(o, &a, 0, NULL, &n, &on) && on;
}

int slip_mac_has_microphone(void) { return device(CFSTR("slipstream-feed")) != kAudioObjectUnknown; }

struct feed { const struct slip_microphone_callbacks *cb; void *user; };

static OSStatus play(AudioObjectID o, const AudioTimeStamp *now, const AudioBufferList *in, const AudioTimeStamp *in_time, AudioBufferList *out,
		     const AudioTimeStamp *out_time, void *p)
{
	struct feed *f = p;
	for (UInt32 b = 0; b < out->mNumberBuffers; b++) {
		float *to = out->mBuffers[b].mData;
		UInt32 left = out->mBuffers[b].mDataByteSize / (2 * sizeof *to);
		if (out->mBuffers[b].mNumberChannels != 2)
			continue;
		while (left) {
			int16_t s[512];
			UInt32 n = left < 256 ? left : 256;
			f->cb->fill(f->user, s, (int32_t)n);
			for (UInt32 i = 0; i < n * 2; i++)
				*to++ = s[i] / 32768.f;
			left -= n;
		}
	}
	return 0;
}

int slip_microphone_run(const struct slip_microphone_callbacks *cb, void *user)
{
	struct feed f = { cb, user };
	AudioObjectID feed = device(CFSTR("slipstream-feed"));
	AudioDeviceIOProcID proc = NULL;
	if (feed == kAudioObjectUnknown || AudioDeviceCreateIOProcID(feed, play, &f, &proc))
		return -1;
	AudioObjectPropertyAddress size = { kAudioDevicePropertyBufferFrameSize, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain };
	UInt32 frames = 240;
	AudioObjectSetPropertyData(feed, &size, 0, NULL, sizeof frames, &frames);
	int failed = AudioDeviceStart(feed, proc) != 0, was = 0;
	while (!failed && cb->wanted(user)) {
		usleep(100000);
		/* The audio server may have been restarted. */
		failed = !is_set(feed, kAudioDevicePropertyDeviceIsAlive);
		int on = is_set(device(CFSTR("slipstream-microphone")), kAudioDevicePropertyDeviceIsRunningSomewhere);
		if (on != was)
			cb->recording(user, was = on);
	}
	AudioDeviceStop(feed, proc);
	AudioDeviceDestroyIOProcID(feed, proc);
	return failed ? -1 : 0;
}
