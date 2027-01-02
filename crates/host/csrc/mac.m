/* macOS: ScreenCaptureKit for picture and sound, and Quartz events for input. */
#import <AppKit/AppKit.h>
#import <IOKit/hidsystem/IOHIDLib.h>
#import <IOKit/hidsystem/IOHIDParameter.h>
#import <IOKit/pwr_mgt/IOPMLib.h>
#import <OpenDirectory/OpenDirectory.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#include "mac.h"
#include <crt_externs.h>
#include <spawn.h>
#include <sys/wait.h>
#include <dlfcn.h>
#include <mach/mach_time.h>
#include <unistd.h>

#define WHY 200
#define RECTS 256


static int64_t to_ns(uint64_t ticks)
{
	static mach_timebase_info_data_t t;
	if (!t.denom)
		mach_timebase_info(&t);
	return (int64_t)((__uint128_t)ticks * t.numer / t.denom);
}

void slip_mac_on_main(dispatch_block_t work)
{
	dispatch_semaphore_t done = dispatch_semaphore_create(0);
	CFRunLoopPerformBlock(CFRunLoopGetMain(), kCFRunLoopDefaultMode, ^{
		@autoreleasepool { work(); }
		dispatch_semaphore_signal(done);
	});
	CFRunLoopWakeUp(CFRunLoopGetMain());
	dispatch_semaphore_wait(done, DISPATCH_TIME_FOREVER);
}

/* ---- Displays ---- */

int slip_mac_screens(struct slip_mac_screen *out, int max)
{
	CGDirectDisplayID ids[16];
	uint32_t n = 0;
	int count = 0;
	if (CGGetActiveDisplayList(16, ids, &n))
		return 0;
	for (uint32_t i = 0; i < n && count < max; i++) {
		CGDisplayModeRef mode = CGDisplayCopyDisplayMode(ids[i]);
		if (!mode)
			continue;
		CGRect r = CGDisplayBounds(ids[i]);
		out[count++] = (struct slip_mac_screen){ r.origin.x, r.origin.y, r.size.width, r.size.height, ids[i],
			(int32_t)CGDisplayModeGetPixelWidth(mode), (int32_t)CGDisplayModeGetPixelHeight(mode) };
		CGDisplayModeRelease(mode);
	}
	return count;
}

static int set_mode(uint32_t id, int width, int height)
{
	NSDictionary *all = @{ (__bridge NSString *)kCGDisplayShowDuplicateLowResolutionModes : @YES };
	NSArray *modes = CFBridgingRelease(CGDisplayCopyAllDisplayModes(id, (__bridge CFDictionaryRef)all));
	CGDisplayModeRef best = NULL;
	double best_fit = 0;
	for (NSObject *m in modes) {
		CGDisplayModeRef mode = (__bridge CGDisplayModeRef)m;
		if (!CGDisplayModeIsUsableForDesktopGUI(mode))
			continue;
		double w = CGDisplayModeGetPixelWidth(mode), h = CGDisplayModeGetPixelHeight(mode);
		double both = fmin(w, width) * fmin(h, height);
		double fit = both / (w * h + (double)width * height - both);
		/* Of two that fit as well, the one with larger text, as on the display itself. */
		if (CGDisplayModeGetWidth(mode) < w)
			fit += 1e-6;
		if (fit > best_fit)
			best = mode, best_fit = fit;
	}
	CGDisplayConfigRef change;
	if (!best || CGBeginDisplayConfiguration(&change))
		return -1;
	CGConfigureDisplayWithDisplayMode(change, id, best, NULL);
	return CGCompleteDisplayConfiguration(change, kCGConfigureForAppOnly);
}

int slip_mac_set_mode(uint32_t id, int width, int height)
{
	__block int r;
	slip_mac_on_main(^{ r = set_mode(id, width, height); });
	return r;
}

void slip_mac_undo_modes(void)
{
	slip_mac_on_main(^{ CGRestorePermanentDisplayConfiguration(); });
}

int slip_mac_missing(int ask)
{
	/* The first call connects to the window server, which the others rely on. */
	CGMainDisplayID();
	NSApplicationLoad();
	int missing = (CGPreflightScreenCaptureAccess() ? 0 : 1) | (CGPreflightPostEventAccess() ? 0 : 2);
	if (ask && missing & 1)
		CGRequestScreenCaptureAccess();
	if (ask && missing & 2)
		CGRequestPostEventAccess();
	return missing;
}

void slip_mac_stay_awake(int on)
{
	static IOPMAssertionID held, active;
	if (on && !held)
		IOPMAssertionCreateWithName(kIOPMAssertionTypeNoDisplaySleep, kIOPMAssertionLevelOn, CFSTR("A Slipstream viewer is connected"), &held);
	if (on)
		/* One that sleeps already needs more. */
		IOPMAssertionDeclareUserActivity(CFSTR("A Slipstream viewer connected"), kIOPMUserActiveRemote, &active);
	if (!on && held) {
		IOPMAssertionRelease(held);
		held = 0;
	}
}

static int is_locked(void)
{
	NSDictionary *d = CFBridgingRelease(CGSessionCopyCurrentDictionary());
	return [d[@"CGSSessionScreenIsLocked"] boolValue];
}

/* CGPreflightPostEventAccess keeps on giving the answer from when the program started. */
int slip_mac_can_lock(void) { return AXIsProcessTrusted(); }

int slip_mac_lock(void)
{
	@autoreleasepool {
		for (int i = 0; !is_locked(); i++) {
			if (i == 150)
				return -1;
			/* Control, Command, and Q */
			for (int down = 1; i % 50 == 0 && down >= 0; down--) {
				CGEventRef e = CGEventCreateKeyboardEvent(NULL, 12, down);
				CGEventSetFlags(e, kCGEventFlagMaskControl | kCGEventFlagMaskCommand);
				CGEventPost(kCGHIDEventTap, e);
				CFRelease(e);
				usleep(20000);
			}
			usleep(20000);
		}
		return 0;
	}
}

/* Somebody who opens the app while the host runs gets to this one, as macOS does not start an app twice. */
@interface SlipOpened : NSObject <NSApplicationDelegate>
@end
@implementation SlipOpened {
	BOOL shown;
}
- (BOOL)applicationShouldHandleReopen:(NSApplication *)app hasVisibleWindows:(BOOL)windows
{
	NSString *exe = NSBundle.mainBundle.executablePath;
	if (shown || ![exe containsString:@".app/Contents/MacOS/"])
		return NO;
	/* The window is another process, so that it does not hold up this one. In a group of its own, as launchd ends ours when
	 * the host is turned off. */
	posix_spawnattr_t a;
	posix_spawnattr_init(&a);
	posix_spawnattr_setflags(&a, POSIX_SPAWN_SETPGROUP);
	posix_spawnattr_setpgroup(&a, 0);
	pid_t child;
	char *args[] = { (char *)exe.fileSystemRepresentation, NULL };
	if (!posix_spawn(&child, args[0], NULL, &a, args, *_NSGetEnviron())) {
		shown = YES;
		dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
			waitpid(child, NULL, 0);
			slip_mac_on_main(^{ self->shown = NO; });
		});
	}
	posix_spawnattr_destroy(&a);
	return NO;
}
@end

void slip_mac_events(void)
{
	static SlipOpened *opened;
	CGMainDisplayID();
	@autoreleasepool {
		/* No icon in the Dock. */
		[NSApplication.sharedApplication setActivationPolicy:NSApplicationActivationPolicyAccessory];
		NSApp.delegate = opened = [SlipOpened new];
	}
	for (;;)
		@autoreleasepool { [NSApp run]; }
}

/* ---- Picture and sound ---- */

/* Who gets the sound. It comes with the picture of the first display, which is less work than a recording of its own. */
static void (*samples)(void *, const int16_t *, int32_t);
static void *samples_user;

@interface SlipOutput : NSObject <SCStreamOutput, SCStreamDelegate>
@end
@implementation SlipOutput {
	@public
	const struct slip_capture_callbacks *cb;
	void *user;
	dispatch_semaphore_t ended;
	NSString *why;
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error
{
	why = error.localizedDescription;
	dispatch_semaphore_signal(ended);
}

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)b ofType:(SCStreamOutputType)type
{
	if (!CMSampleBufferIsValid(b))
		return;
	if (type == SCStreamOutputTypeScreen && cb)
		[self picture:b];
	else if (type == SCStreamOutputTypeAudio && samples)
		[self sound:b];
}

- (void)picture:(CMSampleBufferRef)b
{
	NSArray *all = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(b, false);
	NSDictionary *about = all.firstObject;
	CVPixelBufferRef p = CMSampleBufferGetImageBuffer(b);
	if (!p || [about[SCStreamFrameInfoStatus] integerValue] != SCFrameStatusComplete)
		return;
	struct slip_rect rects[RECTS];
	int n = 0;
	NSArray *dirty = about[SCStreamFrameInfoDirtyRects];
	/* With too many, everything is looked at. */
	for (id d in dirty.count <= RECTS ? dirty : nil) {
		CGRect r;
		if ([d isKindOfClass:NSValue.class])
			r = [d rectValue];
		else if (!CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)d, &r)) {
			n = 0;
			break;
		}
		r = CGRectIntegral(r);
		if (!CGRectIsEmpty(r))
			rects[n++] = (struct slip_rect){ (int32_t)r.origin.x, (int32_t)r.origin.y, (int32_t)r.size.width, (int32_t)r.size.height };
	}
	if (CVPixelBufferLockBaseAddress(p, kCVPixelBufferLock_ReadOnly))
		return;
	struct slip_frame f = {
		.bgra = CVPixelBufferGetBaseAddress(p), .stride = (int32_t)CVPixelBufferGetBytesPerRow(p),
		.width = (int32_t)CVPixelBufferGetWidth(p), .height = (int32_t)CVPixelBufferGetHeight(p),
		.rects = rects, .n_rects = n, .pts_ns = to_ns([about[SCStreamFrameInfoDisplayTime] unsignedLongLongValue]),
	};
	if (f.bgra)
		cb->frame(user, &f);
	CVPixelBufferUnlockBaseAddress(p, kCVPixelBufferLock_ReadOnly);
}

- (void)sound:(CMSampleBufferRef)b
{
	const AudioStreamBasicDescription *a = CMAudioFormatDescriptionGetStreamBasicDescription(CMSampleBufferGetFormatDescription(b));
	struct { AudioBufferList list; AudioBuffer second; } l;
	CMBlockBufferRef held = NULL;
	if (!a || a->mBitsPerChannel != 32 || !(a->mFormatFlags & kAudioFormatFlagIsFloat) || a->mChannelsPerFrame != 2 ||
	    CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(b, NULL, &l.list, sizeof l, NULL, NULL, 0, &held))
		return;
	int apart = l.list.mNumberBuffers == 2, step = apart ? 1 : 2;
	const float *left = l.list.mBuffers[0].mData, *right = apart ? l.list.mBuffers[1].mData : left + 1;
	int frames = (int)(l.list.mBuffers[0].mDataByteSize / sizeof(float)) / step;
	int16_t out[2 * 480];
	for (int at = 0; left && right && at < frames;) {
		int n = MIN(frames - at, 480);
		for (int i = 0; i < n; i++, at++) {
			out[2 * i] = (int16_t)(fmaxf(-1, fminf(1, left[at * step])) * 32767);
			out[2 * i + 1] = (int16_t)(fmaxf(-1, fminf(1, right[at * step])) * 32767);
		}
		samples(samples_user, out, n);
	}
	CFRelease(held);
}
@end

/* What to record, or nil and an explanation. */
/* Two programs must not record from the same path: macOS takes them for one, and ends the recording of the other. */
static SCContentFilter *filter_for(uint32_t id, char *why)
{
	dispatch_semaphore_t got = dispatch_semaphore_create(0);
	__block SCShareableContent *content;
	__block NSString *wrong = @"macOS does not answer";
	[SCShareableContent getShareableContentWithCompletionHandler:^(SCShareableContent *c, NSError *e) {
		content = c;
		if (e)
			wrong = e.localizedDescription;
		dispatch_semaphore_signal(got);
	}];
	dispatch_semaphore_wait(got, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC));
	for (SCDisplay *d in content.displays)
		if (!id || d.displayID == id)
			return [[SCContentFilter alloc] initWithDisplay:d excludingWindows:@[]];
	snprintf(why, WHY, "%s", content ? "the display is gone" : wrong.UTF8String);
	return nil;
}

static int start(SCStream *s, char *why)
{
	dispatch_semaphore_t done = dispatch_semaphore_create(0);
	__block NSString *wrong = nil;
	[s startCaptureWithCompletionHandler:^(NSError *e) {
		wrong = e.localizedDescription;
		dispatch_semaphore_signal(done);
	}];
	if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)))
		wrong = @"macOS does not start to record the screen";
	if (wrong)
		snprintf(why, WHY, "%s", wrong.UTF8String);
	return wrong ? -1 : 0;
}

/* No callback comes after this. */
static void stop(SCStream *s, dispatch_queue_t queue)
{
	dispatch_semaphore_t done = dispatch_semaphore_create(0);
	[s stopCaptureWithCompletionHandler:^(NSError *e) { dispatch_semaphore_signal(done); }];
	dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC));
	dispatch_sync(queue, ^{});
}

static void tell_cursor(const struct slip_capture_callbacks *cb, void *user, double scale)
{
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
	NSCursor *c = NSCursor.currentSystemCursor;
#pragma clang diagnostic pop
	NSSize size = c.image.size;
	int w = (int)ceil(size.width * scale), h = (int)ceil(size.height * scale);
	if (w < 1 || h < 1 || w > 512 || h > 512)
		return;
	NSMutableData *pixels = [NSMutableData dataWithLength:(NSUInteger)(w * h * 4)];
	CGColorSpaceRef rgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
	CGContextRef to = CGBitmapContextCreate(pixels.mutableBytes, w, h, 8, w * 4, rgb, kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little);
	CGColorSpaceRelease(rgb);
	if (!to)
		return;
	[NSGraphicsContext saveGraphicsState];
	NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithCGContext:to flipped:NO];
	[c.image drawInRect:NSMakeRect(0, 0, w, h)];
	[NSGraphicsContext restoreGraphicsState];
	CGContextRelease(to);
	struct slip_cursor out = { w, h, (int32_t)(c.hotSpot.x * scale), (int32_t)(c.hotSpot.y * scale), w * 4, pixels.bytes, 0 };
	cb->cursor(user, &out);
}

int slip_mac_capture(const struct slip_mac_screen *screen, int first, int max_fps, const struct slip_capture_callbacks *cb, int32_t (*wanted)(void *),
		     void *user, char *why)
{
	@autoreleasepool {
		SCContentFilter *filter = filter_for(screen->id, why);
		if (!filter)
			return -1;
		SCStreamConfiguration *c = [SCStreamConfiguration new];
		c.width = (size_t)screen->width;
		c.height = (size_t)screen->height;
		c.pixelFormat = kCVPixelFormatType_32BGRA;
		c.colorSpaceName = kCGColorSpaceSRGB;
		c.showsCursor = NO;
		c.queueDepth = 4;
		if (samples && first) {
			c.capturesAudio = YES;
			/* That is the viewer's microphone. */
			c.excludesCurrentProcessAudio = YES;
			c.sampleRate = 48000;
			c.channelCount = 2;
		}
		CGDisplayModeRef mode = CGDisplayCopyDisplayMode(screen->id);
		double hz = mode ? CGDisplayModeGetRefreshRate(mode) : 0;
		CGDisplayModeRelease(mode);
		/* A limit at the display's own rate would miss some pictures. */
		c.minimumFrameInterval = max_fps >= (hz > 1 ? hz : 60) - 1 ? kCMTimeZero : CMTimeMake(1, max_fps);
		SlipOutput *out = [SlipOutput new];
		out->cb = cb;
		out->user = user;
		out->ended = dispatch_semaphore_create(0);
		dispatch_queue_t queue = dispatch_queue_create("slip.screen", dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0));
		SCStream *s = [[SCStream alloc] initWithFilter:filter configuration:c delegate:out];
		NSError *e = nil;
		dispatch_queue_t sound = dispatch_queue_create("slip.sound", dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0));
		if (![s addStreamOutput:out type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:&e] ||
		    (c.capturesAudio && ![s addStreamOutput:out type:SCStreamOutputTypeAudio sampleHandlerQueue:sound error:&e])) {
			snprintf(why, WHY, "%s", e.localizedDescription.UTF8String);
			return -1;
		}
		if (start(s, why))
			return -1;
		/* It changes with every new shape. Without it, the shape is fetched anyway, but less often. */
		int (*seed)(void) = (int (*)(void))dlsym(RTLD_DEFAULT, "CGSCurrentCursorSeed");
		double scale = screen->w > 0 ? screen->width / screen->w : 1;
		int last = -1, turn = 0, lost = 0;
		while (wanted(user)) {
			if (!dispatch_semaphore_wait(out->ended, dispatch_time(DISPATCH_TIME_NOW, 15 * NSEC_PER_MSEC))) {
				lost = 1;
				break;
			}
			int now = seed ? seed() : turn++ / 8;
			if (now != last) {
				last = now;
				dispatch_sync(queue, ^{ @autoreleasepool { tell_cursor(cb, user, scale); } });
			}
		}
		stop(s, queue);
		dispatch_sync(sound, ^{});
		if (lost)
			snprintf(why, WHY, "%s", out->why.UTF8String ?: "the recording ended");
		return lost ? -1 : 0;
	}
}

int slip_audio_run(void (*to)(void *user, const int16_t *, int32_t frames), void *user)
{
	samples_user = user;
	samples = to;
	for (;;)
		pause();
}

/* ---- Input ---- */

static CGEventSourceRef source(void)
{
	static CGEventSourceRef s;
	if (!s) {
		s = CGEventSourceCreate(kCGEventSourceStateHIDSystemState);
		/* By default, the computer's own mouse and keyboard would be ignored for a moment after every event. */
		CGEventSourceSetLocalEventsSuppressionInterval(s, 0);
	}
	return s;
}

static void post(CGEventRef e, uint64_t flags)
{
	if (!e)
		return;
	CGEventSetFlags(e, flags);
	CGEventPost(kCGHIDEventTap, e);
	CFRelease(e);
}

void slip_mac_mouse(int what, int button, double x, double y, int dx, int dy, int clicks, uint64_t flags)
{
	static const CGEventType types[3][3] = {
		{ kCGEventLeftMouseDragged, kCGEventRightMouseDragged, kCGEventOtherMouseDragged },
		{ kCGEventLeftMouseDown, kCGEventRightMouseDown, kCGEventOtherMouseDown },
		{ kCGEventLeftMouseUp, kCGEventRightMouseUp, kCGEventOtherMouseUp },
	};
	CGEventType t = button < 0 ? kCGEventMouseMoved : types[what][MIN(button, 2)];
	CGEventRef e = CGEventCreateMouseEvent(source(), t, CGPointMake(x, y), (CGMouseButton)MAX(button, 0));
	if (e && what == SLIP_MOVE) {
		CGEventSetIntegerValueField(e, kCGMouseEventDeltaX, dx);
		CGEventSetIntegerValueField(e, kCGMouseEventDeltaY, dy);
	} else if (e) {
		CGEventSetIntegerValueField(e, kCGMouseEventClickState, clicks);
	}
	post(e, flags);
}

void slip_mac_wheel(int dx, int dy, uint64_t flags)
{
	post(CGEventCreateScrollWheelEvent(source(), kCGScrollEventUnitPixel, 2, dy, dx), flags);
}

void slip_mac_key(uint16_t code, int down, int repeats, uint64_t flags)
{
	CGEventRef e = CGEventCreateKeyboardEvent(source(), code, down);
	if (e && repeats)
		CGEventSetIntegerValueField(e, kCGKeyboardEventAutorepeat, 1);
	post(e, flags);
}

void slip_mac_caps_lock(void)
{
	io_connect_t c = 0;
	io_service_t s = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching(kIOHIDSystemClass));
	bool on = false;
	if (!s || IOServiceOpen(s, mach_task_self(), kIOHIDParamConnectType, &c)) {
		if (s)
			IOObjectRelease(s);
		return;
	}
	if (!IOHIDGetModifierLockState(c, kIOHIDCapsLockState, &on))
		IOHIDSetModifierLockState(c, kIOHIDCapsLockState, !on);
	IOServiceClose(c);
	IOObjectRelease(s);
}

void slip_mac_pointer(double *x, double *y)
{
	CGEventRef e = CGEventCreate(NULL);
	CGPoint p = e ? CGEventGetLocation(e) : CGPointZero;
	if (e)
		CFRelease(e);
	*x = p.x;
	*y = p.y;
}

double slip_mac_double_click_seconds(void)
{
	return NSEvent.doubleClickInterval;
}

/* ---- The app ---- */

int slip_mac_ask(const char *title, const char *text, const char *first, const char *second)
{
	@autoreleasepool {
		[NSApplication.sharedApplication setActivationPolicy:NSApplicationActivationPolicyRegular];
		[NSApp activateIgnoringOtherApps:YES];
		NSAlert *a = [NSAlert new];
		a.messageText = @(title) ?: @"";
		a.informativeText = @(text) ?: @"";
		[a addButtonWithTitle:@(first) ?: @"OK"];
		if (second)
			[a addButtonWithTitle:@(second) ?: @""];
		return [a runModal] == NSAlertSecondButtonReturn;
	}
}

/* ---- Accounts ---- */

int slip_mac_password(const char *user, const char *password)
{
	@autoreleasepool {
		ODNode *node = [ODNode nodeWithSession:ODSession.defaultSession type:kODNodeTypeAuthentication error:nil];
		ODRecord *r = [node recordWithRecordType:kODRecordTypeUsers name:@(user) ?: @"" attributes:nil error:nil];
		return r && [r verifyPassword:@(password) ?: @"" error:nil];
	}
}
