// WSL's kernel has a graphics device without hardware behind it (vgem) but not /dev/udmabuf. KWin 6.8 insists on
// the latter for such devices ("faux" ones). Without it, it completes no frame, so the frame times it gives to
// programs stay at zero, and Firefox, which goes by them, freezes. Calling the device an ordinary one makes KWin
// allocate from it, which works. Only for the demo container: ordinary kernels have /dev/udmabuf.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdlib.h>
#include <unistd.h>
#include <xf86drm.h>

// Programs KWin starts do not need this.
__attribute__((constructor)) static void init(void)
{
	unsetenv("LD_PRELOAD");
}

static int relabel(int r, drmDevicePtr *device)
{
	if (r == 0 && device && *device && (*device)->bustype == DRM_BUS_FAUX && access("/dev/udmabuf", F_OK) != 0)
		(*device)->bustype = DRM_BUS_PLATFORM;
	return r;
}

int drmGetDevice(int fd, drmDevicePtr *device)
{
	int (*real)(int, drmDevicePtr *) = dlsym(RTLD_NEXT, "drmGetDevice");
	return relabel(real(fd, device), device);
}

int drmGetDevice2(int fd, uint32_t flags, drmDevicePtr *device)
{
	int (*real)(int, uint32_t, drmDevicePtr *) = dlsym(RTLD_NEXT, "drmGetDevice2");
	return relabel(real(fd, flags, device), device);
}

int drmGetDeviceFromDevId(dev_t id, uint32_t flags, drmDevicePtr *device)
{
	int (*real)(dev_t, uint32_t, drmDevicePtr *) = dlsym(RTLD_NEXT, "drmGetDeviceFromDevId");
	return relabel(real(id, flags, device), device);
}
