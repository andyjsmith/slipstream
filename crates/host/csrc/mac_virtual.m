/* Displays of ours on macOS, in any size. Apple does not document them, so everything here is looked up while running, and
 * without them the host shares the Mac's own display. */
#import <AppKit/AppKit.h>
#include "mac.h"
#include <unistd.h>

@protocol SlipMode
- (id)initWithWidth:(unsigned)w height:(unsigned)h refreshRate:(double)hz;
@end
@protocol SlipSettings
@property unsigned hiDPI;
@property(retain) NSArray *modes;
@end
@protocol SlipDescriptor
@property(retain) NSString *name;
@property unsigned maxPixelsWide, maxPixelsHigh, productID, vendorID, serialNum;
@property CGSize sizeInMillimeters;
@property(retain) dispatch_queue_t queue;
@end
@protocol SlipDisplay
- (id)initWithDescriptor:(id)d;
- (BOOL)applySettings:(id)s;
@property(readonly) unsigned displayID;
@end

#define MOST 4
#define SIDE 8192
#define VENDOR 0x5111

static id<SlipDisplay> ours[MOST];
static int count;

/* macOS has news about displays only for a main thread that handles events, also while it waits for them. */
static void pause_ms(int ms) { CFRunLoopRunInMode(kCFRunLoopDefaultMode, ms / 1000.0, false); usleep(1000); }

static Class find(NSString *name) { return NSClassFromString([@"CGVirtualDisplay" stringByAppendingString:name]); }

int slip_mac_has_virtual(void)
{
	return find(@"") && find(@"Descriptor") && find(@"Settings") && find(@"Mode");
}

static id<SlipDisplay> create(int i)
{
	id<SlipDescriptor> d = [find(@"Descriptor") new];
	d.name = i ? [NSString stringWithFormat:@"Slipstream %d", i + 1] : @"Slipstream";
	d.maxPixelsWide = d.maxPixelsHigh = SIDE;
	/* Macs remember the arrangement of displays by these. */
	d.vendorID = VENDOR;
	d.productID = 1;
	d.serialNum = (unsigned)i + 1;
	d.sizeInMillimeters = CGSizeMake(600, 340);
	d.queue = dispatch_queue_create("slip.displays", DISPATCH_QUEUE_SERIAL);
	return [(id<SlipDisplay>)[find(@"") alloc] initWithDescriptor:d];
}

static int is_ours(CGDirectDisplayID id)
{
	for (int i = 0; i < count; i++)
		if (ours[i].displayID == id)
			return 1;
	return 0;
}

static int size_is(CGDirectDisplayID id, const struct slip_mac_wish *w)
{
	CGDisplayModeRef m = CGDisplayCopyDisplayMode(id);
	int same = m && (int)CGDisplayModeGetPixelWidth(m) == w->width && (int)CGDisplayModeGetPixelHeight(m) == w->height &&
		   /* In points, which can be late. */
		   (int)CGDisplayBounds(id).size.width == w->width / (w->twice ? 2 : 1);
	CGDisplayModeRelease(m);
	return same;
}

/* All displays that can show something, also those that repeat another. */
static int own(CGDirectDisplayID *out)
{
	CGDirectDisplayID all[16];
	uint32_t n = 0;
	int found = 0;
	if (CGGetOnlineDisplayList(16, all, &n))
		return 0;
	for (uint32_t i = 0; i < n; i++)
		if (!is_ours(all[i]))
			out[found++] = all[i];
	return found;
}

/* Otherwise macOS gives our display the size of the one that repeats it. */
static void choose_size(CGDisplayConfigRef change, CGDirectDisplayID id, const struct slip_mac_wish *w)
{
	NSDictionary *all = @{ (__bridge NSString *)kCGDisplayShowDuplicateLowResolutionModes : @YES };
	NSArray *modes = CFBridgingRelease(CGDisplayCopyAllDisplayModes(id, (__bridge CFDictionaryRef)all));
	for (NSObject *o in modes) {
		CGDisplayModeRef m = (__bridge CGDisplayModeRef)o;
		if ((int)CGDisplayModeGetPixelWidth(m) == w->width && (int)CGDisplayModeGetPixelHeight(m) == w->height &&
		    (int)CGDisplayModeGetWidth(m) == w->width / (w->twice ? 2 : 1)) {
			CGConfigureDisplayWithDisplayMode(change, id, m, NULL);
			return;
		}
	}
}

static int arrange(const struct slip_mac_wish *want, int n)
{
	CGDirectDisplayID real[16];
	CGDisplayConfigRef change;
	int reals = own(real);
	if (CGBeginDisplayConfiguration(&change))
		return -1;
	for (int i = 0; i < n; i++) {
		choose_size(change, ours[i].displayID, &want[i]);
		CGConfigureDisplayOrigin(change, ours[i].displayID, want[i].x, want[i].y);
	}
	/* As a copy of the first one, the Mac's own display holds no windows that the viewer cannot see. */
	for (int i = 0; i < reals; i++)
		CGConfigureDisplayMirrorOfDisplay(change, real[i], ours[0].displayID);
	return CGCompleteDisplayConfiguration(change, kCGConfigureForAppOnly);
}

static int apply(id<SlipDisplay> d, const struct slip_mac_wish *w, double hz)
{
	int k = w->twice ? 2 : 1;
	id<SlipSettings> s = [find(@"Settings") new];
	s.hiDPI = (unsigned)w->twice;
	s.modes = @[ [(id<SlipMode>)[find(@"Mode") alloc] initWithWidth:(unsigned)(w->width / k) height:(unsigned)(w->height / k) refreshRate:hz] ];
	return [d applySettings:s];
}

static int settled(const struct slip_mac_wish *want, int n)
{
	for (int i = 0; i < n; i++)
		if (!size_is(ours[i].displayID, &want[i]))
			return 0;
	return 1;
}

static int arranged(const struct slip_mac_wish *want, int n)
{
	CGDirectDisplayID real[16];
	int reals = own(real);
	for (int i = 0; i < reals; i++)
		if (CGDisplayMirrorsDisplay(real[i]) != ours[0].displayID)
			return 0;
	for (int i = 0; i < n; i++) {
		CGRect r = CGDisplayBounds(ours[i].displayID);
		if ((int)r.origin.x != want[i].x || (int)r.origin.y != want[i].y)
			return 0;
	}
	return 1;
}

/* How the computer's own displays were before there were any of ours. */
static struct { CGDirectDisplayID id; CGDisplayModeRef mode; } was[16];

static void remember(void)
{
	CGDirectDisplayID real[16];
	int n = own(real);
	for (int i = 0; i < 16; i++) {
		CGDisplayModeRelease(was[i].mode);
		was[i].id = i < n ? real[i] : 0;
		was[i].mode = i < n ? CGDisplayCopyDisplayMode(real[i]) : NULL;
	}
}

static int is_back(int i)
{
	CGDisplayModeRef m = CGDisplayCopyDisplayMode(was[i].id);
	/* One that is gone needs nothing. */
	int same = !m || (CGDisplayModeGetWidth(m) == CGDisplayModeGetWidth(was[i].mode) && CGDisplayModeGetPixelWidth(m) == CGDisplayModeGetPixelWidth(was[i].mode) &&
			  CGDisplayModeGetHeight(m) == CGDisplayModeGetHeight(was[i].mode));
	CGDisplayModeRelease(m);
	return same;
}

/* macOS leaves them in the size that fitted ours best. */
static void bring_back(void)
{
	for (int tries = 0, good = 0; tries < 100 && good < 15; tries++) {
		CGDisplayConfigRef change;
		int wrong = 0;
		for (int i = 0; i < 16; i++)
			wrong += was[i].mode && !is_back(i);
		good = wrong ? 0 : good + 1;
		if (wrong && !CGBeginDisplayConfiguration(&change)) {
			for (int i = 0; i < 16; i++)
				if (was[i].mode && !is_back(i))
					CGConfigureDisplayWithDisplayMode(change, was[i].id, was[i].mode, NULL);
			CGCompleteDisplayConfiguration(change, kCGConfigureForAppOnly);
		}
		pause_ms(wrong ? 200 : 20);
	}
}

static int set(const struct slip_mac_wish *want, int n, double hz)
{
	if (!slip_mac_has_virtual() || n < 1 || n > MOST)
		return -1;
	/* While the Mac's display sleeps, macOS says yes to a new arrangement and does nothing. */
	for (int i = 0; CGDisplayIsAsleep(CGMainDisplayID()) && i < 250; i++)
		pause_ms(20);
	if (!count)
		remember();
	while (count > n)
		ours[--count] = nil;
	while (count < n) {
		if (!(ours[count] = create(count)))
			return -2;
		count++;
	}
	/* A new arrangement brings back a size that macOS remembers, often only for a moment. Each change takes it up to a
	 * second, and another one meanwhile makes it start over. */
	for (int tries = 0; tries < 6; tries++) {
		for (int i = 0; i < n; i++)
			if (!size_is(ours[i].displayID, &want[i]) && !apply(ours[i], &want[i], hz))
				return -3;
		for (int i = 0; !settled(want, n) && i < 75; i++)
			pause_ms(20);
		if (!(settled(want, n) && arranged(want, n)) && arrange(want, n)) {
			/* It refuses while it still removes a display. */
			pause_ms(300);
			continue;
		}
		for (int i = 0, good = 0; i < 100; i++) {
			good = settled(want, n) && arranged(want, n) ? good + 1 : 0;
			if (good == 5)
				return 0;
			pause_ms(20);
		}
	}
	return -5;
}

int slip_mac_virtual_set(const struct slip_mac_wish *want, int n, double hz)
{
	__block int r;
	slip_mac_on_main(^{ r = set(want, n, hz); });
	return r;
}

uint32_t slip_mac_virtual_id(int i) { return i < count ? ours[i].displayID : 0; }

static void end(void)
{
	CGDirectDisplayID before[MOST], now[16];
	int n = count;
	for (int i = 0; i < n; i++)
		before[i] = ours[i].displayID;
	/* macOS stops the copying by itself. With a change that does so just before, an empty window stays in front of the
	 * wallpaper. */
	while (count)
		ours[--count] = nil;
	for (int tries = 0, left = n; left && tries < 150; tries++) {
		uint32_t online = 0;
		pause_ms(20);
		CGGetOnlineDisplayList(16, now, &online);
		left = 0;
		for (uint32_t i = 0; i < online; i++)
			for (int k = 0; k < n; k++)
				left += now[i] == before[k];
	}
	if (n) {
		bring_back();
		CGDisplayRestoreColorSyncSettings();
	}
}

void slip_mac_virtual_end(void) { slip_mac_on_main(^{ end(); }); }

void slip_mac_darken(void)
{
	CGDirectDisplayID real[16];
	int n = count ? own(real) : 0;
	for (int i = 0; i < n; i++) {
		CGGammaValue v[9];
		if (!CGGetDisplayTransferByFormula(real[i], v, v + 1, v + 2, v + 3, v + 4, v + 5, v + 6, v + 7, v + 8) && !v[1] && !v[4] && !v[7])
			continue;
		/* macOS takes this back when the program ends, however it ends. */
		CGSetDisplayTransferByFormula(real[i], 0, 0, 1, 0, 0, 1, 0, 0, 1);
	}
}
