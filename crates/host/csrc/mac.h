#pragma once
#include "slip.h"

/* A display, in points as macOS places it, and in the pixels it is drawn with. */
struct slip_mac_screen { double x, y, w, h; uint32_t id; int32_t width, height; };
/* The main display comes first. Returns how many there are, up to max. */
int slip_mac_screens(struct slip_mac_screen *, int max);
/* Switches to the closest size that the display offers, until the program ends or this is undone. Returns 0 if that worked. */
int slip_mac_set_mode(uint32_t id, int width, int height);
void slip_mac_undo_modes(void);

/* Bits for what macOS does not allow yet: 1 is recording the screen, 2 is sending input. It asks the user for these. */
int slip_mac_missing(void);
/* Keeps the display on, or lets it sleep. */
void slip_mac_stay_awake(int on);

/* Blocks until wanted returns 0, or the display is gone. All callbacks come from one thread at a time. Returns 0, or why has
 * room for 200 bytes and says what is wrong. */
int slip_mac_capture(const struct slip_mac_screen *, int max_fps, const struct slip_capture_callbacks *, int32_t (*wanted)(void *),
		     void *user, char *why);

enum { SLIP_MOVE, SLIP_PRESS, SLIP_RELEASE };
/* button is 0 for left, 1 for right, and so on, or -1 if none is held. Places are in points. */
void slip_mac_mouse(int what, int button, double x, double y, int dx, int dy, int clicks, uint64_t flags);
void slip_mac_wheel(int dx, int dy, uint64_t flags);
void slip_mac_key(uint16_t code, int down, int repeats, uint64_t flags);
void slip_mac_caps_lock(void);
void slip_mac_pointer(double *x, double *y);
double slip_mac_double_click_seconds(void);

/* Whether this is the password of this account. */
int slip_mac_password(const char *user, const char *password);
