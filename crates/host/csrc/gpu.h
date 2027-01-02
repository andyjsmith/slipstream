#pragma once
#include "slip.h"
#include <stdio.h>
#include <string.h>

/* An encoder on a graphics card. Each kind has this at the start of its own structure. */
struct slip_gpu {
	int (*upload)(struct slip_gpu *, int slot, const uint8_t *y, const uint8_t *uv, int pitch, const uint8_t *unchanged);
	int (*encode)(struct slip_gpu *, int slot, int force_keyframe, const uint8_t **out, int *is_keyframe);
	int (*limit)(struct slip_gpu *, int max_kbps, int buffer_kbit);
	void (*free)(struct slip_gpu *);
	char name[160];
};

/* Writes why it does not work to a text of this size. */
#define WHY 200
#define FAIL(...) do { snprintf(why, WHY, __VA_ARGS__); goto fail; } while (0)

struct slip_gpu *slip_vaapi_new(const struct slip_encoder_config *, char *why);
struct slip_gpu *slip_nvenc_new(const struct slip_encoder_config *, char *why);
struct slip_gpu *slip_mf_new(const struct slip_encoder_config *, char *why);
struct slip_gpu *slip_vt_new(const struct slip_encoder_config *, char *why);
