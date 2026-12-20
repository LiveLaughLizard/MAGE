// Run without a compositor or display server:
// nix-shell -p libgbm libGL libdrm pkg-config --run 'out=$(mktemp) && cc -DTEST_RETRY -Wl,--wrap=open,--wrap=fstat,--wrap=gbm_create_device tests/assist-gpu.c src/assist/portal/pixels/gpu.c $(pkg-config --cflags --libs gbm egl glesv2 libdrm) -ldl -o "$out" && "$out"'
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#include <GLES2/gl2ext.h>
#include <assert.h>
#include <drm_fourcc.h>
#include <fcntl.h>
#include <gbm.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#ifdef TEST_RETRY
#include <sys/stat.h>
#include <sys/sysmacros.h>
// Simulate a first node without GBM support and a second backed by the real
// render node. Do not change the production device paths or open a desktop.
static int retry, rejected = -1, attempts, retries;
static int second = -1;
int __real_fstat(int, struct stat *);
int __wrap_fstat(int fd, struct stat *st) {
    int rc = __real_fstat(fd, st);
    if (fd == second) {
        if (!rc) st->st_rdev = makedev(226, 129);
        second = -1;
    }
    return rc;
}
int __real_open(const char *, int, ...);
struct gbm_device *__real_gbm_create_device(int);
int __wrap_open(const char *path, int flags, ...) {
    assert(!(flags & O_CREAT));
    if (retry && !strcmp(path, "/dev/dri/renderD128")) {
        rejected = __real_open(path, flags);
        assert(rejected >= 0);
        return rejected;
    }
    if (retry && !strcmp(path, "/dev/dri/renderD129")) {
        assert(rejected == -1);
        ++retries;
        second = __real_open("/dev/dri/renderD128", flags);
        return second;
    }
    return __real_open(path, flags);
}
struct gbm_device *__wrap_gbm_create_device(int fd) {
    if (fd == rejected) {
        rejected = -1;
        ++attempts;
        return NULL;
    }
    return __real_gbm_create_device(fd);
}
#endif

int mage_gpu_layout(uint32_t format, uint64_t modifier);
int mage_gpu_read(uint32_t fourcc, uint64_t modifier, uint32_t range, uint32_t matrix,
    int width, int height, int count, const int *fds, const int *offsets,
    const int *strides, unsigned char *rgba);

enum { WIDTH = 1024, HEIGHT = 768, FORMAT = DRM_FORMAT_XRGB8888 };
static unsigned char pixels[HEIGHT][WIDTH][4];

static void paint(EGLDisplay display, EGLContext context, struct gbm_bo *bo,
                  int first, int second) {
    assert(eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context));
    EGLImage image = eglCreateImage(display, EGL_NO_CONTEXT, EGL_NATIVE_PIXMAP_KHR, bo, NULL);
    assert(image != EGL_NO_IMAGE);
    PFNGLEGLIMAGETARGETRENDERBUFFERSTORAGEOESPROC attach =
        (PFNGLEGLIMAGETARGETRENDERBUFFERSTORAGEOESPROC)
        eglGetProcAddress("glEGLImageTargetRenderbufferStorageOES");
    assert(attach);
    GLuint rb, fb;
    glGenRenderbuffers(1, &rb);
    glBindRenderbuffer(GL_RENDERBUFFER, rb);
    attach(GL_RENDERBUFFER, image);
    glGenFramebuffers(1, &fb);
    glBindFramebuffer(GL_FRAMEBUFFER, fb);
    glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, rb);
    assert(glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE);

    // The off-centre rectangle exposes both a vertical flip and a channel swap.
    int rgb = gbm_bo_get_format(bo) == FORMAT;
    glClearColor(first / 255.f, second / 255.f, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glEnable(GL_SCISSOR_TEST);
    glScissor(0, 0, 367, 219);
    glClearColor(rgb ? 0 : (first == 100 ? 16 : 128) / 255.f, rgb ? 1 : 128 / 255.f, 1, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glDisable(GL_SCISSOR_TEST);
    glFinish();
    assert(glGetError() == GL_NO_ERROR);
    glDeleteFramebuffers(1, &fb);
    glDeleteRenderbuffers(1, &rb);
    assert(eglDestroyImage(display, image));
    assert(eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT));
}

static void check(struct gbm_bo *bo) {
    uint64_t modifier = gbm_bo_get_modifier(bo);
    int count = gbm_bo_get_plane_count(bo);
    fprintf(stderr, "Testing modifier %#" PRIx64 " with %d planes.\n", modifier, count);
    assert(count > 0 && count <= 4);
    int fds[4], offsets[4], strides[4];
    for (int i = 0; i < count; ++i) {
        fds[i] = gbm_bo_get_fd_for_plane(bo, i);
        assert(fds[i] >= 0);
        offsets[i] = gbm_bo_get_offset(bo, i);
        strides[i] = gbm_bo_get_stride_for_plane(bo, i);
    }
    unsigned char *rgba = &pixels[0][0][0];
    assert(mage_gpu_layout(FORMAT, modifier) == count);
    assert(mage_gpu_read(FORMAT, modifier, 0, 0, WIDTH, HEIGHT, count,
        fds, offsets, strides, rgba) == 1);
    for (int y = 0; y < HEIGHT; ++y) {
        for (int x = 0; x < WIDTH; ++x) {
            unsigned char *p = pixels[y][x];
            int cyan = x < 367 && y < 219 ? 255 : 0;
            assert(p[0] == 255 - cyan && p[1] == cyan && p[2] == cyan && p[3] == 255);
        }
    }
    assert(mage_gpu_read(FORMAT, modifier, 0, 0, WIDTH, HEIGHT, count - 1,
        fds, offsets, strides, rgba) == 0);
    strides[0] = 0;
    assert(mage_gpu_read(FORMAT, modifier, 0, 0, WIDTH, HEIGHT, count,
        fds, offsets, strides, rgba) == 0);
    for (int i = 0; i < count; ++i)
        close(fds[i]);
}

static void yuv(struct gbm_device *device, EGLDisplay display, EGLContext context,
                uint32_t format, uint64_t modifier) {
    int count = mage_gpu_layout(format, modifier);
    if (!count && format != DRM_FORMAT_NV12)
        return;
    fprintf(stderr, "Testing %.4s modifier %#" PRIx64 ".\n", (char *)&format, modifier);
    int interleaved = format == DRM_FORMAT_NV12 || format == DRM_FORMAT_NV21;
    int swap = format == DRM_FORMAT_NV21 || format == DRM_FORMAT_YVU420;
    assert(count == (interleaved ? 2 : 3));
    struct gbm_bo *planes[3];
    int fds[3], offsets[3], strides[3];
    for (int i = 0; i < count; ++i) {
        int shift = i != 0;
        planes[i] = gbm_bo_create_with_modifiers(device, WIDTH >> shift, HEIGHT >> shift,
            i && interleaved ? DRM_FORMAT_GR88 : DRM_FORMAT_R8, &modifier, 1);
        assert(planes[i] && gbm_bo_get_modifier(planes[i]) == modifier);
        int cr = (i == 2) != swap;
        paint(display, context, planes[i], !i ? 100 : cr ? 180 : 88, cr ? 88 : 180);
        fds[i] = gbm_bo_get_fd(planes[i]);
        offsets[i] = gbm_bo_get_offset(planes[i], 0);
        strides[i] = gbm_bo_get_stride(planes[i]);
    }
    // Reference RGB for Y=100, Cb=88, Cr=180, allowing driver rounding.
    static const int samples[][5] = {
        {1, 3, 182, 83, 26}, {1, 4, 173, 77, 29}, {1, 6, 177, 77, 25},
        {2, 3, 191, 79, 13}, {2, 4, 181, 71, 17}, {2, 6, 185, 71, 12},
    };
    unsigned char *rgba = &pixels[0][0][0];
    for (size_t i = 0; i < sizeof(samples) / sizeof(samples[0]); ++i) {
        const int *s = samples[i];
        assert(mage_gpu_read(format, modifier, s[0], s[1], WIDTH, HEIGHT,
            count, fds, offsets, strides, rgba));
        unsigned char *p = pixels[HEIGHT - 1][WIDTH - 1];
        fprintf(stderr, "Range %d matrix %d: %d %d %d.\n", s[0], s[1], p[0], p[1], p[2]);
        for (int c = 0; c < 3; ++c) {
            assert(abs(p[c] - s[2 + c]) <= 2);
            assert(abs(rgba[c] - (s[0] == 1 ? 16 : 0)) <= 2);
        }
    }
    assert(!mage_gpu_read(format, modifier, 2, 0, WIDTH, HEIGHT,
        count, fds, offsets, strides, rgba));
    strides[1] = (interleaved ? WIDTH : WIDTH / 2) - 1;
    assert(!mage_gpu_read(format, modifier, 2, 4, WIDTH, HEIGHT,
        count, fds, offsets, strides, rgba));
    for (int i = 0; i < count; ++i) {
        close(fds[i]);
        gbm_bo_destroy(planes[i]);
    }
}

int main(void) {
    int fd = open("/dev/dri/renderD128", O_RDWR | O_CLOEXEC);
    assert(fd >= 0);
    struct gbm_device *device = gbm_create_device(fd);
    assert(device);
#ifdef TEST_RETRY
    retry = 1;
#endif
    EGLDisplay display = eglGetPlatformDisplay(EGL_PLATFORM_GBM_KHR, device, NULL);
    assert(eglInitialize(display, NULL, NULL));
    const EGLint attrs[] = {EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE};
    EGLContext context = eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attrs);
    assert(context != EGL_NO_CONTEXT);
    PFNEGLQUERYDMABUFMODIFIERSEXTPROC query =
        (PFNEGLQUERYDMABUFMODIFIERSEXTPROC)eglGetProcAddress("eglQueryDmaBufModifiersEXT");
    EGLuint64KHR modifiers[256];
    EGLint n;
    assert(query && query(display, FORMAT, 256, modifiers, NULL, &n));
    int tested[2] = {0};
    for (int i = 0; i < n; ++i) {
        uint64_t mod = modifiers[i];
        if (!IS_AMD_FMT_MOD(mod))
            continue;
        int compressed = AMD_FMT_MOD_GET(DCC, mod);
        if (tested[compressed])
            continue;
        struct gbm_bo *bo = gbm_bo_create_with_modifiers2(device, WIDTH, HEIGHT,
            FORMAT, &mod, 1, GBM_BO_USE_RENDERING);
        if (!bo)
            continue;
        assert(gbm_bo_get_modifier(bo) == mod);
        paint(display, context, bo, 255, 0);
        check(bo);
        if (!compressed) {
            yuv(device, display, context, DRM_FORMAT_NV12, mod);
            yuv(device, display, context, DRM_FORMAT_NV21, mod);
            yuv(device, display, context, DRM_FORMAT_YUV420, mod);
            yuv(device, display, context, DRM_FORMAT_YVU420, mod);
        }
        gbm_bo_destroy(bo);
        tested[compressed] = 1;
    }
    assert(tested[0]);
#ifdef TEST_RETRY
    assert(attempts && attempts == retries);
    printf("Render node fallback passed for %d probes/imports.\n", retries);
#endif
    puts(tested[1] ? "AMD tiled and DCC passed." : "AMD tiled passed. DCC unavailable.");
    eglDestroyContext(display, context);
    eglTerminate(display);
    gbm_device_destroy(device);
    close(fd);
}
