// Films with a camera on Linux, by way of the kernel's V4L2.
#include <errno.h>
#include <fcntl.h>
#include <linux/videodev2.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <unistd.h>

#define BUFFERS 4

struct mode {
    uint32_t width, height, fps;
    // 0 for JPEG files, 1 for YUYV
    uint32_t raw;
};

struct camera {
    int fd, count, held;
    struct { void *at; size_t length; } buffers[BUFFERS];
};

static int ask(int fd, unsigned long what, void *with) {
    int r;
    do r = ioctl(fd, what, with); while (r < 0 && errno == EINTR);
    return r;
}

static const uint32_t FORMATS[] = {V4L2_PIX_FMT_MJPEG, V4L2_PIX_FMT_JPEG, V4L2_PIX_FMT_YUYV};

static int open_number(int number) {
    char path[32];
    snprintf(path, sizeof path, "/dev/video%d", number);
    return open(path, O_RDWR | O_NONBLOCK | O_CLOEXEC);
}

static uint32_t rate(int fd, uint32_t format, uint32_t width, uint32_t height) {
    uint32_t best = 0;
    struct v4l2_frmivalenum i = {.pixel_format = format, .width = width, .height = height};
    for (; i.index < 64 && ask(fd, VIDIOC_ENUM_FRAMEINTERVALS, &i) == 0; i.index++) {
        struct v4l2_fract f = i.type == V4L2_FRMIVAL_TYPE_DISCRETE ? i.discrete : i.stepwise.min;
        uint32_t fps = f.numerator ? (f.denominator + f.numerator / 2) / f.numerator : 0;
        // More than 30 is no use here.
        if (fps > 30) fps = i.type == V4L2_FRMIVAL_TYPE_DISCRETE ? 0 : 30;
        if (fps > best) best = fps;
        if (i.type != V4L2_FRMIVAL_TYPE_DISCRETE) break;
    }
    // Some do not say.
    return i.index == 0 && !best ? 30 : best;
}

// The camera with this number: its name, and up to `most` sizes. Returns how many, or -1 if there is no such camera.
int slip_camera_look(int number, char name[33], struct mode *modes, int most) {
    int fd = open_number(number), n = 0;
    if (fd < 0) return -1;
    struct v4l2_capability c = {0};
    if (ask(fd, VIDIOC_QUERYCAP, &c) < 0 || !((c.capabilities & V4L2_CAP_DEVICE_CAPS ? c.device_caps : c.capabilities) & V4L2_CAP_VIDEO_CAPTURE)) {
        close(fd);
        return -1;
    }
    memcpy(name, c.card, 32);
    name[32] = 0;
    for (int k = 0; k < 3; k++) {
        struct v4l2_frmsizeenum s = {.pixel_format = FORMATS[k]};
        for (; s.index < 64 && n < most && ask(fd, VIDIOC_ENUM_FRAMESIZES, &s) == 0; s.index++) {
            if (s.type != V4L2_FRMSIZE_TYPE_DISCRETE) {
                static const uint32_t usual[][2] = {{1920, 1080}, {1280, 720}, {640, 480}};
                for (int j = 0; j < 3 && n < most; j++) {
                    if (usual[j][0] <= s.stepwise.max_width && usual[j][1] <= s.stepwise.max_height)
                        modes[n++] = (struct mode){usual[j][0], usual[j][1], rate(fd, FORMATS[k], usual[j][0], usual[j][1]), k == 2};
                }
                break;
            }
            modes[n++] = (struct mode){s.discrete.width, s.discrete.height, rate(fd, FORMATS[k], s.discrete.width, s.discrete.height), k == 2};
        }
    }
    close(fd);
    return n;
}

void slip_camera_close(struct camera *c) {
    if (!c) return;
    int type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
    ask(c->fd, VIDIOC_STREAMOFF, &type);
    for (int i = 0; i < c->count; i++) munmap(c->buffers[i].at, c->buffers[i].length);
    close(c->fd);
    free(c);
}

// NULL with errno if it does not work.
struct camera *slip_camera_open(int number, const struct mode *m) {
    struct camera *c = calloc(1, sizeof *c);
    if (!c) return NULL;
    c->held = -1;
    if ((c->fd = open_number(number)) < 0) {
        free(c);
        return NULL;
    }
    int type = V4L2_BUF_TYPE_VIDEO_CAPTURE, good = 0;
    for (int k = m->raw ? 2 : 0; k < (m->raw ? 3 : 2) && !good; k++) {
        struct v4l2_format f = {.type = type};
        f.fmt.pix.width = m->width;
        f.fmt.pix.height = m->height;
        f.fmt.pix.pixelformat = FORMATS[k];
        f.fmt.pix.field = V4L2_FIELD_NONE;
        if (ask(c->fd, VIDIOC_S_FMT, &f) < 0) goto fail;
        good = f.fmt.pix.pixelformat == FORMATS[k] && f.fmt.pix.width == m->width && f.fmt.pix.height == m->height
            && (!m->raw || f.fmt.pix.bytesperline == m->width * 2);
    }
    if (!good) {
        errno = EINVAL;
        goto fail;
    }
    struct v4l2_streamparm p = {.type = type};
    p.parm.capture.timeperframe = (struct v4l2_fract){1, m->fps};
    // Not all have a choice.
    ask(c->fd, VIDIOC_S_PARM, &p);
    struct v4l2_requestbuffers r = {.count = BUFFERS, .type = type, .memory = V4L2_MEMORY_MMAP};
    if (ask(c->fd, VIDIOC_REQBUFS, &r) < 0) goto fail;
    for (uint32_t i = 0; i < r.count && i < BUFFERS; i++) {
        struct v4l2_buffer b = {.index = i, .type = type, .memory = V4L2_MEMORY_MMAP};
        if (ask(c->fd, VIDIOC_QUERYBUF, &b) < 0) goto fail;
        void *at = mmap(NULL, b.length, PROT_READ, MAP_SHARED, c->fd, b.m.offset);
        if (at == MAP_FAILED) goto fail;
        c->buffers[i].at = at;
        c->buffers[i].length = b.length;
        c->count++;
        if (ask(c->fd, VIDIOC_QBUF, &b) < 0) goto fail;
    }
    if (!c->count || ask(c->fd, VIDIOC_STREAMON, &type) < 0) goto fail;
    return c;
fail:;
    int why = errno;
    slip_camera_close(c);
    errno = why;
    return NULL;
}

// Waits up to 100 ms for the newest picture. It stays valid until the next call. Returns its length, 0 for none, or -1.
int64_t slip_camera_read(struct camera *c, const uint8_t **data) {
    if (c->held >= 0) {
        struct v4l2_buffer b = {.index = c->held, .type = V4L2_BUF_TYPE_VIDEO_CAPTURE, .memory = V4L2_MEMORY_MMAP};
        c->held = -1;
        if (ask(c->fd, VIDIOC_QBUF, &b) < 0) return -1;
    }
    struct pollfd p = {.fd = c->fd, .events = POLLIN};
    int n = poll(&p, 1, 100);
    if (n <= 0) return n < 0 && errno != EINTR ? -1 : 0;
    struct v4l2_buffer b = {.type = V4L2_BUF_TYPE_VIDEO_CAPTURE, .memory = V4L2_MEMORY_MMAP};
    if (ask(c->fd, VIDIOC_DQBUF, &b) < 0) return errno == EAGAIN ? 0 : -1;
    if (b.index >= (uint32_t)c->count) return -1;
    c->held = b.index;
    if (b.flags & V4L2_BUF_FLAG_ERROR || b.bytesused > c->buffers[b.index].length) return 0;
    *data = c->buffers[b.index].at;
    return b.bytesused;
}
