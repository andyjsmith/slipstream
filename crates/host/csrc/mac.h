#pragma once
#include "slip.h"

#ifdef __OBJC__
/* Runs this on the main thread, the only one that may change displays, and waits for it. Not through the main queue: macOS
 * needs that itself to get done with a change, and would wait for ten seconds. */
void slip_mac_on_main(void (^)(void));
#endif

/* A display, in points as macOS places it, and in the pixels it is drawn with. */
struct slip_mac_screen { double x, y, w, h; uint32_t id; int32_t width, height; };
/* The main display comes first. Returns how many there are, up to max. */
int slip_mac_screens(struct slip_mac_screen *, int max);
/* Switches to the closest size that the display offers, until the program ends or this is undone. Returns 0 if that worked. */
int slip_mac_set_mode(uint32_t id, int width, int height);
void slip_mac_undo_modes(void);

/* A display to have: where its corner is in points, and its size in pixels. With twice, everything on it has twice the size. */
struct slip_mac_wish { int32_t x, y, width, height, twice; };
/* Displays of our own, which take the place of the computer's. Returns 0 if that worked. */
int slip_mac_has_virtual(void);
int slip_mac_virtual_set(const struct slip_mac_wish *, int n, double hz);
/* 0 if there is none with this number. */
uint32_t slip_mac_virtual_id(int i);
void slip_mac_virtual_end(void);
/* Makes the computer's own displays black while there are displays of ours. */
void slip_mac_darken(void);

/* Whether macOS lets this program press keys, which locking takes. */
int slip_mac_can_lock(void);
/* Locks the screen. Returns 0 once it is, or if it was already. */
int slip_mac_lock(void);
/* For the main thread: macOS tells programs about changes of displays only through this. Does not return. */
void slip_mac_events(void);

/* Bits for what macOS does not allow yet: 1 is recording the screen, 2 is sending input. With ask, macOS asks the user for these, every
 * time. */
int slip_mac_missing(int ask);
/* Keeps the display on, or lets it sleep. */
void slip_mac_stay_awake(int on);

/* first: this recording also brings the sound. Blocks until wanted returns 0, or the display is gone. All callbacks come from one thread at a time. Returns 0, or why has
 * room for 200 bytes and says what is wrong. */
int slip_mac_capture(const struct slip_mac_screen *, int first, int max_fps, const struct slip_capture_callbacks *, int32_t (*wanted)(void *),
		     void *user, char *why);

enum { SLIP_MOVE, SLIP_PRESS, SLIP_RELEASE };
/* button is 0 for left, 1 for right, and so on, or -1 if none is held. Places are in points. */
void slip_mac_mouse(int what, int button, double x, double y, int dx, int dy, int clicks, uint64_t flags);
void slip_mac_wheel(int dx, int dy, uint64_t flags);
void slip_mac_key(uint16_t code, int down, int repeats, uint64_t flags);
void slip_mac_caps_lock(void);
void slip_mac_pointer(double *x, double *y);
double slip_mac_double_click_seconds(void);

/* Shows a message from the main thread. second may be NULL. Returns 1 if that button was chosen. */
int slip_mac_ask(const char *title, const char *text, const char *first, const char *second);

/* Whether the driver for the microphone is installed. */
int slip_mac_has_microphone(void);

/* Whether this is the password of this account. */
int slip_mac_password(const char *user, const char *password);
