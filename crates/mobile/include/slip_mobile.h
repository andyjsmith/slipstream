/* The Rust part of the iOS app: connection, pictures, touch, and keys. See `crates/mobile`.
 * Call all of it on one thread. Every function but slip_app_start takes NULL and does nothing then. */
#ifndef SLIP_MOBILE_H
#define SLIP_MOBILE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct slip_app slip_app;

enum {
    SLIP_APP_STATUS = 1, SLIP_APP_TRUST, SLIP_APP_LOGIN, SLIP_APP_CONNECTED, SLIP_APP_LOST, SLIP_APP_ASK, SLIP_APP_ENDED, SLIP_APP_CLIPBOARD,
    SLIP_APP_ACCEPTS, SLIP_APP_RECORDING, SLIP_APP_NOTICE, SLIP_APP_COPIED_IMAGE, SLIP_APP_COPIED_FILES, SLIP_APP_TRANSFER,
    SLIP_APP_TRANSFER_ENDED, SLIP_APP_BUZZ, SLIP_APP_FIRST_PICTURE
};

/* Comes on other threads. The pointers are valid until it returns. */
typedef void (*slip_app_news)(void *user, int32_t kind, bool flag, int64_t number, const char *text, const char *detail, const uint8_t *data, size_t size);

typedef struct {
    int32_t fps, quality, mbps, mode;
    bool sound;
    /* The desktop's size: 0 its own on computers with real monitors and else this one, 1 always this one, 2 always its own. */
    int32_t fit;
} slip_app_settings;

/* A size of 0 leaves the desktop as it is. NULL if it cannot start. */
slip_app *slip_app_start(void *user, slip_app_news news, const char *address, const char *user_name, const char *password, int32_t width,
                         int32_t height, int32_t scale, float density, bool touchpad, bool clipboard, slip_app_settings settings);
/* Waits a moment. No news comes after this. */
void slip_app_stop(slip_app *app);
void slip_app_trust(slip_app *app);
void slip_app_login(slip_app *app, const char *user_name, const char *password);
void slip_app_again(slip_app *app);
/* Draws on this CAMetalLayer, or on none. The old one is not used any longer once this returns. */
void slip_app_layer(slip_app *app, void *layer, uint32_t width, uint32_t height);
void slip_app_resize(slip_app *app, uint32_t width, uint32_t height);
/* Something covers this many pixels from below. */
void slip_app_covered(slip_app *app, float pixels);
void slip_app_settings_change(slip_app *app, slip_app_settings settings);
void slip_app_touchpad(slip_app *app, bool on);
void slip_app_zoom(slip_app *app);
/* Phases: 0 down, 1 move, 2 up, 3 canceled. */
void slip_app_touch(slip_app *app, int32_t phase, int64_t id, float x, float y);
void slip_app_mouse(slip_app *app, float x, float y);
/* Left, right, middle, back, forward. */
void slip_app_button(slip_app *app, int32_t button, bool pressed);
void slip_app_wheel(slip_app *app, int32_t dx, int32_t dy);
/* A key by its USB number, as UIKey has it. */
void slip_app_key(slip_app *app, uint32_t usage, bool pressed);
/* A key by its Linux number, together with the keys that wait for it. */
void slip_app_tap(slip_app *app, uint16_t code);
/* Holds Ctrl, Alt, Shift, or the Windows key (0 to 3) for the next key, or no longer. Returns the bits of all that wait. */
uint32_t slip_app_modifier(slip_app *app, uint32_t which);
/* Returns how many of the characters cannot be typed. */
uint32_t slip_app_text(slip_app *app, const char *text);
void slip_app_release_all(slip_app *app);
void slip_app_copy_text(slip_app *app, const char *text);
void slip_app_copy_image(slip_app *app, const uint8_t *png, size_t size);
/* Paths, with a line for each. */
void slip_app_send_files(slip_app *app, const char *files);
void slip_app_cancel(slip_app *app, int64_t transfer);
void slip_app_microphone(slip_app *app, bool on);
/* Writes at most `size` bytes with the zero at the end. */
void slip_app_stats(slip_app *app, char *out, size_t size);
/* Forgets how to recognize a host. */
void slip_app_forget(const char *address);
bool slip_app_same_host(const char *a, const char *b);

#endif
