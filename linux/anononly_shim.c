// LD_PRELOAD shim: clears AMDGPU_GEM_USERPTR_ANONONLY so VIctory can import a section view as a GPU user pointer
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdarg.h>
#include <stdint.h>
#include <sys/ioctl.h>

#define DRM_IOCTL_AMDGPU_GEM_USERPTR 0xc0186451UL
#define AMDGPU_GEM_USERPTR_ANONONLY (1u << 1)

static int (*real_ioctl)(int, unsigned long, ...) = 0;

/* RADV/libdrm refuses to import a section's view as a user pointer unless it
 * is anonymous (AMDGPU_GEM_USERPTR_ANONONLY in drm_amdgpu_gem_userptr).
 * Clear it so VIctory's in-place heap on a section view can be imported. */
int ioctl(int fd, unsigned long request, ...) {
    va_list ap; va_start(ap, request);
    void *arg = va_arg(ap, void *);
    va_end(ap);
    if (!real_ioctl) real_ioctl = dlsym(RTLD_NEXT, "ioctl");
    if (request == DRM_IOCTL_AMDGPU_GEM_USERPTR && arg)
        *(uint32_t *)((char *)arg + 16) &= ~AMDGPU_GEM_USERPTR_ANONONLY;
    return real_ioctl(fd, request, arg);
}
