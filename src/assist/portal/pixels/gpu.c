// Import only layouts advertised by the selected render node. The caller
// retains all descriptors and supplies width * height * 4 writable bytes.
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#include <GLES2/gl2ext.h>
#include <fcntl.h>
#include <gbm.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <unistd.h>

static int has(const char *list, const char *name) {
    size_t n = strlen(name);
    const char *p = list;
    while (p && (p = strstr(p, name))) {
        if ((p == list || p[-1] == ' ') && (!p[n] || p[n] == ' '))
            return 1;
        p += n;
    }
    return 0;
}

static int pixel_bytes(uint32_t format) {
    switch (format) {
    case GBM_FORMAT_NV12:
    case GBM_FORMAT_NV21:
    case GBM_FORMAT_YUV420:
    case GBM_FORMAT_YVU420:
        return 1;
    case GBM_FORMAT_YUYV:
    case GBM_FORMAT_UYVY:
        return 2;
    case GBM_FORMAT_RGB888:
    case GBM_FORMAT_BGR888:
        return 3;
    case GBM_FORMAT_XRGB8888:
    case GBM_FORMAT_XBGR8888:
    case GBM_FORMAT_RGBX8888:
    case GBM_FORMAT_BGRX8888:
    case GBM_FORMAT_ARGB8888:
    case GBM_FORMAT_ABGR8888:
    case GBM_FORMAT_RGBA8888:
    case GBM_FORMAT_BGRA8888:
        return 4;
    default:
        return 0;
    }
}

static int supported(EGLDisplay display, EGLint format, uint64_t modifier,
                     EGLBoolean *external) {
    const char *ext = eglQueryString(display, EGL_EXTENSIONS);
    if (!has(ext, "EGL_EXT_image_dma_buf_import") ||
        !has(ext, "EGL_EXT_image_dma_buf_import_modifiers") ||
        !has(ext, "EGL_KHR_no_config_context") ||
        !has(ext, "EGL_KHR_surfaceless_context"))
        return 0;

    PFNEGLQUERYDMABUFFORMATSEXTPROC formats =
        (PFNEGLQUERYDMABUFFORMATSEXTPROC)eglGetProcAddress("eglQueryDmaBufFormatsEXT");
    PFNEGLQUERYDMABUFMODIFIERSEXTPROC modifiers =
        (PFNEGLQUERYDMABUFMODIFIERSEXTPROC)eglGetProcAddress("eglQueryDmaBufModifiersEXT");
    enum { limit = 1024 };
    EGLint codes[limit], n;
    EGLuint64KHR values[limit];
    EGLBoolean flags[limit];
    if (!formats || !modifiers || !formats(display, limit, codes, &n) ||
        n <= 0 || n > limit)
        return 0;
    int i = 0;
    while (i < n && codes[i] != format)
        ++i;
    if (i == n || !modifiers(display, format, limit, values, flags, &n) ||
        n <= 0 || n > limit)
        return 0;
    for (i = 0; i < n; ++i) {
        if (values[i] == modifier) {
            *external = flags[i];
            return 1;
        }
    }
    return 0;
}

static EGLImage import_image(EGLDisplay display, EGLint format, uint64_t modifier,
                             EGLint range, EGLint matrix,
                             int width, int height, int count, const int *fds,
                             const int *offsets, const int *strides) {
    static const EGLAttrib keys[4][5] = {
#define PLANE(i) { EGL_DMA_BUF_PLANE##i##_FD_EXT, EGL_DMA_BUF_PLANE##i##_OFFSET_EXT, \
                   EGL_DMA_BUF_PLANE##i##_PITCH_EXT, EGL_DMA_BUF_PLANE##i##_MODIFIER_LO_EXT, \
                   EGL_DMA_BUF_PLANE##i##_MODIFIER_HI_EXT }
        PLANE(0), PLANE(1), PLANE(2), PLANE(3)
#undef PLANE
    };
    EGLAttrib attrs[6 + 4 + 4 * 10 + 1] = {
        EGL_WIDTH, width, EGL_HEIGHT, height, EGL_LINUX_DRM_FOURCC_EXT, format
    };
    int n = 6;
    if (matrix) {
        attrs[n++] = EGL_YUV_COLOR_SPACE_HINT_EXT;
        attrs[n++] = matrix;
        attrs[n++] = EGL_SAMPLE_RANGE_HINT_EXT;
        attrs[n++] = range;
    }
    for (int i = 0; i < count; ++i) {
        EGLint values[] = {fds[i], offsets[i], strides[i],
                           (EGLint)modifier, (EGLint)(modifier >> 32)};
        for (int j = 0; j < 5; ++j) {
            attrs[n++] = keys[i][j];
            attrs[n++] = values[j];
        }
    }
    attrs[n] = EGL_NONE;
    return eglCreateImage(display, EGL_NO_CONTEXT, EGL_LINUX_DMA_BUF_EXT, NULL, attrs);
}

static int shader(GLuint program, GLenum type, const char *source) {
    GLuint id = glCreateShader(type);
    GLint compiled = 0;
    glShaderSource(id, 1, &source, NULL);
    glCompileShader(id);
    glGetShaderiv(id, GL_COMPILE_STATUS, &compiled);
    if (compiled)
        glAttachShader(program, id);
    glDeleteShader(id);
    return compiled;
}

// Sampling also works for images that cannot themselves be framebuffer
// attachments. All GL objects belong to this single-use private context.
static int read_image(EGLImage image, EGLBoolean external, int width, int height,
                      unsigned char *rgba) {
    const char *ext = (const char *)glGetString(GL_EXTENSIONS);
    PFNGLEGLIMAGETARGETTEXTURE2DOESPROC bind_image =
        (PFNGLEGLIMAGETARGETTEXTURE2DOESPROC)eglGetProcAddress("glEGLImageTargetTexture2DOES");
    GLint max_size = 0, viewport[2] = {0};
    glGetIntegerv(GL_MAX_TEXTURE_SIZE, &max_size);
    glGetIntegerv(GL_MAX_VIEWPORT_DIMS, viewport);
    if (!bind_image || !has(ext, external ? "GL_OES_EGL_image_external" : "GL_OES_EGL_image") ||
        width > max_size || height > max_size || width > viewport[0] || height > viewport[1])
        return 0;

    GLuint textures[2], framebuffer;
    glGenTextures(2, textures);
    glBindTexture(GL_TEXTURE_2D, textures[0]);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, width, height, 0, GL_RGBA, GL_UNSIGNED_BYTE, NULL);
    glGenFramebuffers(1, &framebuffer);
    glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, textures[0], 0);
    if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE)
        return 0;

    GLenum target = external ? GL_TEXTURE_EXTERNAL_OES : GL_TEXTURE_2D;
    glBindTexture(target, textures[1]);
    glTexParameteri(target, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(target, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glTexParameteri(target, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(target, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    bind_image(target, image);
    if (glGetError() != GL_NO_ERROR)
        return 0;

    GLuint program = glCreateProgram();
    const char *fragment = external ?
        "#extension GL_OES_EGL_image_external : require\n"
        "uniform samplerExternalOES src; varying highp vec2 uv;"
        "void main(){gl_FragColor=texture2D(src,uv);}" :
        "uniform sampler2D src; varying highp vec2 uv;"
        "void main(){gl_FragColor=texture2D(src,uv);}";
    if (!shader(program, GL_VERTEX_SHADER,
                "attribute vec2 pos; varying highp vec2 uv;"
                "void main(){gl_Position=vec4(pos,0.,1.); uv=(pos+1.)*0.5;}") ||
        !shader(program, GL_FRAGMENT_SHADER, fragment))
        return 0;
    glBindAttribLocation(program, 0, "pos");
    glLinkProgram(program);
    GLint linked = 0;
    glGetProgramiv(program, GL_LINK_STATUS, &linked);
    if (!linked)
        return 0;
    glUseProgram(program);
    glDisable(GL_DITHER);
    glViewport(0, 0, width, height);
    // Both sampling and readback start with row zero, without a display flip.
    const GLfloat triangle[] = {-1, -1, 3, -1, -1, 3};
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, triangle);
    glEnableVertexAttribArray(0);
    glDrawArrays(GL_TRIANGLES, 0, 3);
    if (glGetError() != GL_NO_ERROR)
        return 0;
    glReadPixels(0, 0, width, height, GL_RGBA, GL_UNSIGNED_BYTE, rgba);
    return glGetError() == GL_NO_ERROR;
}

struct frame {
    int width, height, count;
    const int *fds, *offsets, *strides;
    EGLint range, matrix;
    unsigned char *rgba;
};

static int base_planes(uint32_t format) {
    if (format == GBM_FORMAT_NV12 || format == GBM_FORMAT_NV21)
        return 2;
    if (format == GBM_FORMAT_YUV420 || format == GBM_FORMAT_YVU420)
        return 3;
    return 1;
}

static int plane_count(struct gbm_device *device, uint32_t format, uint64_t modifier) {
    int n = gbm_device_get_format_modifier_plane_count(device, format, modifier);
    int base = base_planes(format);
    // Mesa can advertise a tiled YUV import through EGL but not expose it
    // through GBM. Only infer the count for independently tiled planes
    // without compression metadata.
    if (n <= 0 && base > 1 &&
        gbm_device_get_format_modifier_plane_count(device, GBM_FORMAT_R8, modifier) == 1 &&
        (base == 3 ||
         gbm_device_get_format_modifier_plane_count(device, GBM_FORMAT_GR88, modifier) == 1))
        n = base;
    return n >= base && n <= 4 ? n : 0;
}

static int on_device(int render_fd, uint32_t fourcc, uint64_t modifier,
                     const struct frame *frame) {
    struct gbm_device *device = gbm_create_device(render_fd);
    if (!device)
        return 0;
    int ok = 0;
    EGLenum previous = eglQueryAPI();
    EGLBoolean external;
    EGLint major_version, minor_version;
    EGLDisplay display = eglGetPlatformDisplay(EGL_PLATFORM_GBM_KHR, device, NULL);
    if (display == EGL_NO_DISPLAY || !eglInitialize(display, &major_version, &minor_version))
        goto done;
    if (major_version < 1 || (major_version == 1 && minor_version < 5) ||
        !supported(display, fourcc, modifier, &external))
        goto terminate;
    int count = plane_count(device, fourcc, modifier);
    if (!frame) {
        ok = count;
        goto terminate;
    }
    if (count != frame->count || !eglBindAPI(EGL_OPENGL_ES_API))
        goto terminate;
    const EGLint attrs[] = {EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE};
    EGLContext context = eglCreateContext(display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attrs);
    if (context != EGL_NO_CONTEXT) {
        if (eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context)) {
            EGLImage image = import_image(display, fourcc, modifier, frame->range,
                frame->matrix, frame->width, frame->height, count,
                frame->fds, frame->offsets, frame->strides);
            if (image != EGL_NO_IMAGE) {
                ok = read_image(image, external || frame->matrix, frame->width,
                                frame->height, frame->rgba);
                eglDestroyImage(display, image);
            }
            eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
        }
        eglDestroyContext(display, context);
    }
    eglBindAPI(previous);
terminate:
    eglTerminate(display);
done:
    gbm_device_destroy(device);
    return ok;
}

// A node can advertise a modifier but still fail to import another GPU's
// allocation. Try the next matching node in that case, too.
static int select_device(uint32_t format, uint64_t modifier, const struct frame *frame) {
    if (!pixel_bytes(format) || !modifier || modifier == UINT64_C(0x00ffffffffffffff) ||
        modifier == UINT64_MAX || eglGetCurrentContext() != EGL_NO_CONTEXT)
        return 0;
    for (int node = 128; node < 192; ++node) {
        char path[32];
        snprintf(path, sizeof(path), "/dev/dri/renderD%d", node);
        int fd = open(path, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
        if (fd < 0)
            continue;
        struct stat st;
        int result = 0;
        if (!fstat(fd, &st) && S_ISCHR(st.st_mode) &&
            major(st.st_rdev) == 226 && minor(st.st_rdev) == (unsigned)node)
            result = on_device(fd, format, modifier, frame);
        close(fd);
        if (result)
            return result;
    }
    return 0;
}

int mage_gpu_layout(uint32_t format, uint64_t modifier) {
    return select_device(format, modifier, NULL);
}

int mage_gpu_read(uint32_t fourcc, uint64_t modifier, uint32_t range, uint32_t matrix,
                  int width, int height, int count, const int *fds,
                  const int *offsets, const int *strides, unsigned char *rgba) {
    int bytes = pixel_bytes(fourcc), base = base_planes(fourcc);
    if (!bytes || width <= 0 || height <= 0 || width > 16384 || height > 16384 ||
        width * height > 16777216 || count < base || count > 4 ||
        !fds || !offsets || !strides || !rgba)
        return 0;
    struct frame frame = {width, height, count, fds, offsets, strides, 0, 0, rgba};
    if (bytes <= 2) {
        // The caller has resolved unspecified SPA colorimetry.
        if ((range != 1 && range != 2) || (matrix != 3 && matrix != 4 && matrix != 6) ||
            (bytes == 2 && width % 2))
            return 0;
        frame.range = range == 1 ? EGL_YUV_FULL_RANGE_EXT : EGL_YUV_NARROW_RANGE_EXT;
        frame.matrix = matrix == 3 ? EGL_ITU_REC709_EXT :
                       matrix == 4 ? EGL_ITU_REC601_EXT : EGL_ITU_REC2020_EXT;
    }
    for (int i = 0; i < count; ++i) {
        struct stat st;
        if (offsets[i] < 0 || strides[i] <= 0 || fstat(fds[i], &st) || st.st_size <= 0)
            return 0;
        // Auxiliary plane geometry is modifier-specific. Check one pitch
        // there, and the complete visible extent on each color plane.
        int rows = !i ? height : i < base ? (height + 1) / 2 : 1;
        int row = !i ? width * bytes : i < base ?
            ((width + 1) / 2) * (base == 2 ? 2 : 1) : strides[i];
        uint64_t span = (uint64_t)(rows - 1) * strides[i] + row;
        struct pollfd ready = {.fd = fds[i], .events = POLLIN};
        if (strides[i] < row || span + offsets[i] > (uint64_t)st.st_size ||
            poll(&ready, 1, 250) != 1 || ready.revents != POLLIN)
            return 0;
    }
    return select_device(fourcc, modifier, &frame);
}
