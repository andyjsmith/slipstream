/* Connects, shows what happens, and saves the picture after some seconds:
 *   cc shot.c -lslipstream -o shot
 *   SLIP_PASSWORD=... ./shot slip://node/101 root picture.ppm [seconds] [text to type] */
#include <slipstream.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#define sleep_ms(n) Sleep(n)
#else
#include <unistd.h>
#define sleep_ms(n) usleep((n) * 1000)
#endif

/* A real program would pass the callbacks' content to its main thread. Reading these after slip_close is safe,
 * because no callback runs after that. */
static uint8_t *picture;
static uint32_t width, height;
static unsigned pictures;
static volatile int over;

static void on_picture(void *user, const slip_picture *p) {
    (void)user;
    if (p->screen != 0) return;
    pictures++;
    if (p->width != width || p->height != height) {
        width = p->width, height = p->height;
        picture = realloc(picture, (size_t)width * height * 4);
    }
    /* Only what changed has to be copied. */
    for (size_t i = 0; i < p->changed_count; i++) {
        const slip_rect *r = &p->changed[i];
        for (uint32_t y = r->y; y < r->y + r->height; y++)
            memcpy(picture + ((size_t)y * width + r->x) * 4, p->pixels + y * p->stride + (size_t)r->x * 4, (size_t)r->width * 4);
    }
}

static void on_event(void *user, const slip_event *e) {
    (void)user;
    static const char *names[] = { "", "status", "trust", "login", "connected", "lost", "ask", "ended", "cursor", "clipboard" };
    printf("%s: %s %s", names[e->kind], e->text ? e->text : "", e->detail ? e->detail : "");
    if (e->cursor) printf("%ux%u", e->cursor->width, e->cursor->height);
    printf("\n");
    if (e->kind == SLIP_ENDED || e->kind == SLIP_LOGIN || e->kind == SLIP_TRUST || e->kind == SLIP_ASK) over = 1;
}

int main(int argc, char **argv) {
    if (argc < 4) return fprintf(stderr, "usage: shot ADDRESS USER FILE [SECONDS] [TEXT]\n"), 2;
    slip_screen screen = { 0, 0, 1280, 720, 0 };
    slip_options o = {
        .abi = SLIP_ABI, .address = argv[1], .user = argv[2], .password = getenv("SLIP_PASSWORD"), .accept_new = true, .clipboard = true,
        .settings = slip_default_settings(), .screens = &screen, .screen_count = 1, .on_event = on_event, .on_picture = on_picture,
    };
    const char *error;
    slip_client *c = slip_connect(&o, &error);
    if (!c) return fprintf(stderr, "%s\n", error), 1;
    int seconds = argc > 4 ? atoi(argv[4]) : 3;
    for (int i = 0; i < seconds * 10 && !over; i++) {
        sleep_ms(100);
        slip_mouse_move(c, 0, 200 + i % 100, 300);
        if (i == 10 && argc > 5) {
            /* Letters and spaces only, by their place on a US keyboard. */
            static const char places[] = "\x1e\x30\x2e\x20\x12\x21\x22\x23\x17\x24\x25\x26\x32\x31\x18\x19\x10\x13\x1f\x14\x16\x2f\x11\x2d\x15\x2c";
            for (const char *t = argv[5]; *t; t++) {
                uint32_t code = *t >= 'a' && *t <= 'z' ? (uint32_t)places[*t - 'a'] : *t == '\n' ? 0x1c : 0x39;
                slip_key_scancode(c, code, true);
                slip_key_scancode(c, code, false);
            }
        }
        slip_stats s;
        if (i % 10 == 9 && slip_get_stats(c, &s))
            printf("%ux%u, %.0f FPS, %.1f Mbps, network %.1f ms, decoding on the %s\n", s.width, s.height, s.fps, s.mbps, s.network_ms, s.decoder);
    }
    slip_close(c);
    if (!picture) return fprintf(stderr, "no picture\n"), 1;
    FILE *f = fopen(argv[3], "wb");
    if (!f) return perror(argv[3]), 1;
    fprintf(f, "P6\n%u %u\n255\n", width, height);
    for (size_t i = 0; i < (size_t)width * height; i++) {
        uint8_t rgb[3] = { picture[i * 4 + 2], picture[i * 4 + 1], picture[i * 4] };
        fwrite(rgb, 3, 1, f);
    }
    fclose(f);
    printf("%u pictures, saved %ux%u\n", pictures, width, height);
    return 0;
}
