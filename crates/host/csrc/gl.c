/* Reads pictures that QEMU drew with OpenGL from the graphics card. The libraries are loaded only when they are needed. */
#include "gpu.h"
#include <dlfcn.h>
#include <fcntl.h>
#include <stdlib.h>
#include <unistd.h>

/* The little that is needed of EGL, OpenGL ES and GBM, so that building takes none of their headers. */
enum {
	EGL_NONE = 0x3038, EGL_ES_API = 0x30A0, EGL_MAJOR = 0x3098, EGL_PLATFORM_GBM = 0x31D7, EGL_LINUX_DMA_BUF = 0x3270,
	EGL_HEIGHT = 0x3056, EGL_WIDTH = 0x3057, EGL_FOURCC = 0x3271, EGL_PLANE0_FD = 0x3272, EGL_PLANE0_MODIFIER = 0x3443,
	GL_TEXTURE_2D = 0x0DE1, GL_FILTER_MIN = 0x2801, GL_FILTER_MAG = 0x2800, GL_NEAREST = 0x2600, GL_FRAMEBUFFER = 0x8D40,
	GL_COLOR0 = 0x8CE0, GL_COMPLETE = 0x8CD5, GL_ROW_LENGTH = 0x0D02, GL_BGRA = 0x80E1, GL_BYTES = 0x1401,
};
#define NO_MODIFIER 0x00ffffffffffffffull

#define FUNCTIONS(X)                                                                                                   \
	X(void *, eglGetPlatformDisplayEXT, unsigned, void *, const int *)                                             \
	X(unsigned, eglInitialize, void *, int *, int *)                                                               \
	X(unsigned, eglTerminate, void *)                                                                              \
	X(unsigned, eglBindAPI, unsigned)                                                                              \
	X(void *, eglCreateContext, void *, void *, void *, const int *)                                               \
	X(unsigned, eglDestroyContext, void *, void *)                                                                 \
	X(unsigned, eglMakeCurrent, void *, void *, void *, void *)                                                    \
	X(void *, eglCreateImageKHR, void *, void *, unsigned, void *, const int *)                                    \
	X(unsigned, eglDestroyImageKHR, void *, void *)                                                                \
	X(void, glGenTextures, int, unsigned *)                                                                        \
	X(void, glDeleteTextures, int, const unsigned *)                                                               \
	X(void, glBindTexture, unsigned, unsigned)                                                                     \
	X(void, glTexParameteri, unsigned, unsigned, int)                                                              \
	X(void, glEGLImageTargetTexture2DOES, unsigned, void *)                                                        \
	X(void, glGenFramebuffers, int, unsigned *)                                                                    \
	X(void, glDeleteFramebuffers, int, const unsigned *)                                                           \
	X(void, glBindFramebuffer, unsigned, unsigned)                                                                 \
	X(void, glFramebufferTexture2D, unsigned, unsigned, unsigned, unsigned, int)                                   \
	X(unsigned, glCheckFramebufferStatus, unsigned)                                                                \
	X(void, glPixelStorei, unsigned, int)                                                                          \
	X(void, glReadPixels, int, int, int, int, unsigned, unsigned, void *)                                          \
	X(unsigned, glGetError, void)

static struct {
#define X(type, f, ...) type (*f)(__VA_ARGS__);
	FUNCTIONS(X)
#undef X
	void *(*gbm_create_device)(int);
	void (*gbm_device_destroy)(void *);
	int ready;
} gl;

static int load(void)
{
	if (gl.ready)
		return gl.ready > 0;
	void *egl = dlopen("libEGL.so.1", RTLD_NOW), *gbm = dlopen("libgbm.so.1", RTLD_NOW);
	void *(*find)(const char *) = egl ? (void *(*)(const char *))dlsym(egl, "eglGetProcAddress") : NULL;
	int ok = gbm && find && (gl.gbm_create_device = (void *(*)(int))dlsym(gbm, "gbm_create_device")) &&
		 (gl.gbm_device_destroy = (void (*)(void *))dlsym(gbm, "gbm_device_destroy"));
	/* Both stay loaded: drivers do not survive being taken away. */
#define X(type, f, ...) ok = ok && ((gl.f = (type (*)(__VA_ARGS__))dlsym(egl, #f)) || (gl.f = (type (*)(__VA_ARGS__))find(#f)));
	FUNCTIONS(X)
#undef X
	gl.ready = ok ? 1 : -1;
	return ok;
}

struct slip_gl {
	int fd;
	void *gbm, *dpy, *context, *image;
	unsigned texture, framebuffer;
};

static void forget(struct slip_gl *g)
{
	gl.glDeleteFramebuffers(1, &g->framebuffer);
	gl.glDeleteTextures(1, &g->texture);
	if (g->image)
		gl.eglDestroyImageKHR(g->dpy, g->image);
	g->image = NULL;
	g->texture = g->framebuffer = 0;
}

void slip_gl_free(struct slip_gl *g)
{
	if (!g)
		return;
	if (g->context) {
		forget(g);
		gl.eglMakeCurrent(g->dpy, NULL, NULL, NULL);
		gl.eglDestroyContext(g->dpy, g->context);
	}
	if (g->dpy)
		gl.eglTerminate(g->dpy);
	if (g->gbm)
		gl.gbm_device_destroy(g->gbm);
	if (g->fd >= 0)
		close(g->fd);
	free(g);
}

struct slip_gl *slip_gl_new(const char *path, char *why)
{
	if (!load()) {
		snprintf(why, WHY, "libEGL or libgbm is not installed");
		return NULL;
	}
	struct slip_gl *g = calloc(1, sizeof(*g));
	if (!g)
		return NULL;
	if ((g->fd = open(path, O_RDWR | O_CLOEXEC)) < 0)
		FAIL("%s cannot be opened", path);
	if (!(g->gbm = gl.gbm_create_device(g->fd)) || !(g->dpy = gl.eglGetPlatformDisplayEXT(EGL_PLATFORM_GBM, g->gbm, NULL)))
		FAIL("%s has no OpenGL driver", path);
	if (!gl.eglInitialize(g->dpy, NULL, NULL) || !gl.eglBindAPI(EGL_ES_API))
		FAIL("%s does not start OpenGL", path);
	static const int attributes[] = { EGL_MAJOR, 3, EGL_NONE };
	if (!(g->context = gl.eglCreateContext(g->dpy, NULL, NULL, attributes)))
		FAIL("%s has no OpenGL ES 3", path);
	if (!gl.eglMakeCurrent(g->dpy, NULL, NULL, g->context)) {
		gl.eglDestroyContext(g->dpy, g->context);
		g->context = NULL;
		FAIL("%s cannot draw without a window", path);
	}
	return g;
fail:
	slip_gl_free(g);
	return NULL;
}

int slip_gl_import(struct slip_gl *g, int width, int height, uint32_t fourcc, uint64_t modifier, int planes, const int *fds,
		   const uint32_t *offsets, const uint32_t *strides, char *why)
{
	int a[48], n = 0;
	forget(g);
	a[n++] = EGL_WIDTH, a[n++] = width;
	a[n++] = EGL_HEIGHT, a[n++] = height;
	a[n++] = EGL_FOURCC, a[n++] = (int)fourcc;
	for (int i = 0; i < planes && i < 4; i++) {
		/* File, offset and stride of each plane follow each other, except that the fourth came later. */
		int first = i < 3 ? EGL_PLANE0_FD + 3 * i : 0x3440, mod = EGL_PLANE0_MODIFIER + 2 * i;
		a[n++] = first, a[n++] = fds[i];
		a[n++] = first + 1, a[n++] = (int)offsets[i];
		a[n++] = first + 2, a[n++] = (int)strides[i];
		if (modifier != NO_MODIFIER) {
			a[n++] = mod, a[n++] = (int)(modifier & 0xffffffff);
			a[n++] = mod + 1, a[n++] = (int)(modifier >> 32);
		}
	}
	a[n] = EGL_NONE;
	while (gl.glGetError())
		;
	if (!(g->image = gl.eglCreateImageKHR(g->dpy, NULL, EGL_LINUX_DMA_BUF, NULL, a)))
		FAIL("the graphics card does not take pictures of kind %.4s with modifier %#llx", (const char *)&fourcc, (unsigned long long)modifier);
	gl.glGenTextures(1, &g->texture);
	gl.glBindTexture(GL_TEXTURE_2D, g->texture);
	gl.glTexParameteri(GL_TEXTURE_2D, GL_FILTER_MIN, GL_NEAREST);
	gl.glTexParameteri(GL_TEXTURE_2D, GL_FILTER_MAG, GL_NEAREST);
	gl.glEGLImageTargetTexture2DOES(GL_TEXTURE_2D, g->image);
	gl.glGenFramebuffers(1, &g->framebuffer);
	gl.glBindFramebuffer(GL_FRAMEBUFFER, g->framebuffer);
	gl.glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR0, GL_TEXTURE_2D, g->texture, 0);
	if (gl.glGetError() || gl.glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_COMPLETE)
		FAIL("the graphics card cannot read pictures of kind %.4s with modifier %#llx", (const char *)&fourcc, (unsigned long long)modifier);
	return 0;
fail:
	forget(g);
	return -1;
}

int slip_gl_read(struct slip_gl *g, int x, int y, int w, int h, uint8_t *bgra, int stride)
{
	if (!g->image)
		return -1;
	gl.glPixelStorei(GL_ROW_LENGTH, stride / 4);
	gl.glReadPixels(x, y, w, h, GL_BGRA, GL_BYTES, bgra);
	return gl.glGetError() ? -1 : 0;
}
