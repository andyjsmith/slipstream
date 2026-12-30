/* Slipstream: shows a remote desktop, or a virtual machine's own screen, inside any program.
 *
 * The library connects, logs in, decodes and plays sound. It hands over ready pictures and takes keys, mouse and
 * clipboard texts. How to use it:
 * https://andyjsmith.github.io/slipstream/technical/library/
 *
 * Every function may be called from any thread. The callbacks come from the library's own threads: hand their
 * content over to the thread that draws, and return soon. Pointers in them are valid until they return. */
#ifndef SLIPSTREAM_H
#define SLIPSTREAM_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Changes whenever programs have to be compiled again. */
#define SLIP_ABI 4
#define SLIP_NO_LIMIT UINT32_MAX
#define SLIP_MAX_SCREENS 4

typedef struct slip_client slip_client;

/* What matters most: the highest frame rate, less work for the host, or little bandwidth. */
enum { SLIP_MODE_SPEED, SLIP_MODE_LOW_CPU, SLIP_MODE_LOW_BANDWIDTH };

/* Which size the desktop has: that of the computer's own monitors if it has real ones and else the one asked for, always the
   one asked for, or always its own. */
enum { SLIP_SIZE_AUTO, SLIP_SIZE_VIEWER, SLIP_SIZE_HOST };

/* What to ask the host for. It may cap any of it. */
typedef struct {
    uint32_t fps;          /* highest frame rate; 0 takes the host's limit */
    uint32_t quality;      /* sharpness of moving pictures, 1 to 100 */
    uint32_t bitrate_mbps; /* bandwidth in megabits per second; 0 follows the network, SLIP_NO_LIMIT goes up to the host's limit */
    bool exact;            /* send areas that stopped changing again as exact pixels */
    bool sound;            /* play the host's sound */
    int mode;              /* one of SLIP_MODE_ */
    int size;              /* one of SLIP_SIZE_ */
} slip_settings;

/* One screen of the desktop: its place among the others and its size, in pixels. */
typedef struct {
    int32_t x, y;
    uint32_t width, height;
    uint32_t scale;        /* how large things are drawn, in percent; 0 leaves it to the desktop */
} slip_screen;

typedef struct {
    uint32_t x, y, width, height;
} slip_rect;

/* One screen as it looks now. */
typedef struct {
    uint32_t screen;
    uint32_t width, height;
    size_t stride;          /* bytes per row */
    const uint8_t *pixels;  /* blue, green, red, 255 */
    const slip_rect *changed; /* what looks different since the last call; everything after a change of size */
    size_t changed_count;
} slip_picture;

typedef enum {
    SLIP_STATUS = 1,   /* text: what is going on, for people to read */
    SLIP_TRUST,        /* the host was never seen before, or (flag) is not the one it was. text: its identity.
                          Go on with slip_trust, or close */
    SLIP_LOGIN,        /* an account is needed. text: why the last one was refused, or NULL. Go on with slip_login */
    SLIP_CONNECTED,    /* text: the host's name. detail: the kind of desktop. number: how many screens it can have */
    SLIP_LOST,         /* the line broke; the library keeps trying until SLIP_CONNECTED comes again */
    SLIP_ASK,          /* someone ended this on purpose. text: what happened. flag: another viewer took over. Go on with slip_again, or close */
    SLIP_ENDED,        /* it is over. text: why. Only slip_close is left to do */
    SLIP_CURSOR,       /* the mouse pointer looks different now, see `cursor`. NULL there hides it */
    SLIP_CLIPBOARD,    /* text was copied on the desktop */
    SLIP_ACCEPTS,      /* after SLIP_CONNECTED. flag: the host can take a microphone, see slip_microphone. number: what
                          else it takes, as the sum of SLIP_TAKES_ */
    SLIP_RECORDING,    /* flag: a program on the desktop records from the microphone now, or has stopped */
    SLIP_NOTICE,       /* text: something for people to read once */
    SLIP_COPIED_IMAGE, /* an image was copied on the desktop. data, size: a PNG file */
    SLIP_COPIED_FILES, /* files were copied on the desktop. files: where they are on this computer now. The library
                          deletes them after two more copies or a day */
    SLIP_TRANSFER,     /* transfer: how far files are that take longer. Comes ten times a second */
    SLIP_TRANSFER_ENDED /* transfer: they are there, or were stopped. text: why they did not arrive, or NULL.
                          `done` is less than `total` if somebody canceled it */
} slip_event_kind;

enum {
    SLIP_TAKES_IMAGES = 1, /* see slip_copy_image */
    SLIP_TAKES_FILES = 2,  /* see slip_copy_files */
    SLIP_TAKES_DROPS = 4   /* see slip_send_files */
};

typedef struct {
    uint32_t width, height, hot_x, hot_y;
    const uint8_t *pixels;  /* blue, green, red, alpha; colors are multiplied by alpha already. No space between rows */
} slip_cursor;

typedef struct {
    uint64_t id;            /* for slip_cancel_transfer */
    const char *name;       /* the first file, and how many others there are */
    bool sending;           /* to the desktop */
    bool dropped;           /* by slip_send_files, and not to the clipboard */
    uint64_t done, total;   /* in bytes */
} slip_transfer;

typedef struct {
    slip_event_kind kind;
    bool flag;
    uint32_t number;
    const char *text;       /* UTF-8, like all texts here */
    const char *detail;
    const slip_cursor *cursor;
    const uint8_t *data;
    size_t size;
    const char *const *files;
    size_t file_count;
    const slip_transfer *transfer;
} slip_event;

typedef struct {
    int abi;                 /* SLIP_ABI */
    const char *address;     /* slip://host, slip://host:port, slip://node/101 for a virtual machine on it; the
                                slip:// may be left out */
    const char *user;        /* may be NULL: SLIP_LOGIN follows */
    const char *password;    /* the same */
    const char *key;         /* a pairing key instead of an account, or NULL */
    const char *fingerprint; /* the only identity to accept, as 64 hex digits, or NULL */
    bool accept_new;         /* do not ask about hosts never seen before */
    bool remember;           /* use the list of known hosts that this person's viewer keeps, and add to it */
    bool clipboard;          /* report what is copied on the desktop: texts, images, and files */
    bool no_gpu;             /* decode on the CPU even where a GPU could */
    slip_settings settings;  /* see slip_default_settings */
    const slip_screen *screens; /* what to start with; none keeps what the desktop has */
    size_t screen_count;

    void *user_data;         /* handed to both callbacks */
    void (*on_event)(void *user_data, const slip_event *event);
    void (*on_picture)(void *user_data, const slip_picture *picture);
} slip_options;

typedef struct {
    float fps, mbps, network_ms; /* over about the last second */
    uint32_t width, height;      /* the first screen's size */
    const char *decoder;         /* "CPU" or "GPU" */
} slip_stats;

/* The version of the library, such as "0.1.0". */
const char *slip_version(void);
slip_settings slip_default_settings(void);

/* Starts connecting and returns at once. NULL if the options make no sense; `error` (may be NULL) then points to a
 * text that says why, and stays valid until the next call on this thread. */
slip_client *slip_connect(const slip_options *options, const char **error);
/* Disconnects. No callback runs once this has returned, so never call it from one, and do not make a callback wait
 * for the thread that calls this. Takes well under a second. NULL is fine. */
void slip_close(slip_client *client);

/* Answers to events. */
void slip_trust(slip_client *client);
void slip_login(slip_client *client, const char *user, const char *password);
void slip_again(slip_client *client);

/* Input. Positions are in pixels of the screen's picture. */
void slip_mouse_move(slip_client *client, uint32_t screen, double x, double y);
/* Moves the mouse by an amount instead, for games that hide the pointer and turn the view. Meant for a program that has
 * locked its own pointer. */
void slip_mouse_motion(slip_client *client, int32_t dx, int32_t dy);
/* Whether the host does that. Known once connected; ask before locking the pointer, which would be stuck otherwise. */
bool slip_takes_motion(slip_client *client);
typedef enum { SLIP_LEFT, SLIP_RIGHT, SLIP_MIDDLE, SLIP_BACK, SLIP_FORWARD } slip_button;
void slip_mouse_button(slip_client *client, slip_button button, bool pressed);
/* 120 is one notch of a wheel. Positive is down and to the right. */
void slip_wheel(slip_client *client, int32_t dx, int32_t dy);
/* Keys go by their place on the keyboard, not by what is printed on them: as Linux numbers them (evdev)... */
void slip_key(slip_client *client, uint32_t evdev, bool pressed);
/* ...or as PC scan codes (set 1), which Windows and SPICE use. Extended keys, 0xE0 on the wire, are 0x100 + code.
 * False if there is no such key. */
bool slip_key_scancode(slip_client *client, uint32_t scancode, bool pressed);
/* Lets go of everything held. Call this when your window loses the keyboard. */
void slip_release_all(slip_client *client);

/* Text was copied on this side. */
void slip_clipboard(slip_client *client, const char *text);
/* An image was copied on this side, as a PNG file of up to 64 MB. */
void slip_copy_image(slip_client *client, const uint8_t *png, size_t size);
/* Files and folders were copied on this side, up to 512 MB together. They are sent now, and can then be pasted there. */
void slip_copy_files(slip_client *client, const char *const *files, size_t count);
/* Sends files and folders of any size to the user's downloads there, for example when they were dropped on the window. */
void slip_send_files(slip_client *client, const char *const *files, size_t count);
/* Ends a transfer, see SLIP_TRANSFER. */
void slip_cancel_transfer(slip_client *client, uint64_t id);
/* Shares this computer's microphone, or stops that. Off at first. It only records while a program on the desktop does. */
void slip_microphone(slip_client *client, bool on);
void slip_change_settings(slip_client *client, const slip_settings *settings);
/* Asks for other screens. The pictures that follow say what it became. */
void slip_change_screens(slip_client *client, const slip_screen *screens, size_t count);
/* False while there is nothing to tell. */
bool slip_get_stats(slip_client *client, slip_stats *stats);

#ifdef __cplusplus
}
#endif
#endif
