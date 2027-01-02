#include "gpu.h"

struct slip_gpu *slip_gpu_new(int kind, const struct slip_encoder_config *c, char *why)
{
	switch (kind) {
#ifdef __linux__
	case 0:
		return slip_vaapi_new(c, why);
#endif
#if (defined(__x86_64__) && !defined(__APPLE__)) || defined(__linux__)
	case 1:
		return slip_nvenc_new(c, why);
#endif
#ifdef _WIN32
	case 2:
		return slip_mf_new(c, why);
#endif
#ifdef __APPLE__
	case 3:
		return slip_vt_new(c, why);
#endif
	}
	snprintf(why, WHY, "not available on this system");
	return NULL;
}

const char *slip_gpu_name(const struct slip_gpu *g)
{
	return g->name;
}

int slip_gpu_upload(struct slip_gpu *g, int slot, const uint8_t *y, const uint8_t *uv, int pitch, const uint8_t *unchanged)
{
	return g->upload(g, slot, y, uv, pitch, unchanged);
}

int slip_gpu_encode(struct slip_gpu *g, int slot, int force, const uint8_t **out, int *key)
{
	return g->encode(g, slot, force, out, key);
}

int slip_gpu_limit(struct slip_gpu *g, int max_kbps, int buffer_kbit)
{
	return g->limit(g, max_kbps, buffer_kbit);
}

void slip_gpu_free(struct slip_gpu *g)
{
	if (g)
		g->free(g);
}
