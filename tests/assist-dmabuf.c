// Provide alternating black and white frames in linear or tiled NV12 or tiled BGRx.
#define _GNU_SOURCE
#include <assert.h>
#include <fcntl.h>
#include <linux/dma-buf.h>
#include <linux/udmabuf.h>
#include <pipewire/pipewire.h>
#include <spa/param/video/format-utils.h>
#include <sys/ioctl.h>
#include <sys/mman.h>

static struct pw_stream *stream;
static int blocks = 2, stride = 352, size = 131072;
#ifdef USE_GBM
#include <gbm.h>
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#include <GLES2/gl2ext.h>
static struct gbm_device *gpu;
static uint64_t modifier;
static bool tiled_yuv;
struct tiled_frame {
    struct gbm_bo *y_or_rgb, *uv;
};
static EGLDisplay display;
static PFNGLEGLIMAGETARGETRENDERBUFFERSTORAGEOESPROC bind_image;

static void init_renderer(void) {
    display = eglGetPlatformDisplay(EGL_PLATFORM_GBM_KHR, gpu, NULL);
    assert(display && eglInitialize(display, NULL, NULL));
    const EGLint attrs[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
    EGLContext context = eglCreateContext(display, NULL, EGL_NO_CONTEXT, attrs);
    assert(context && eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, context));
    bind_image = (PFNGLEGLIMAGETARGETRENDERBUFFERSTORAGEOESPROC)
        eglGetProcAddress("glEGLImageTargetRenderbufferStorageOES");
    assert(bind_image);
}

static struct gbm_bo *tiled_buffer(uint32_t format) {
    bool uv = format == GBM_FORMAT_GR88;
    struct gbm_bo *bo = gbm_bo_create_with_modifiers2(gpu, uv ? 160 : 320, uv ? 120 : 240,
        format, &modifier, 1, GBM_BO_USE_RENDERING);
    assert(bo && gbm_bo_get_modifier(bo) == modifier);
    if (tiled_yuv)
        assert(gbm_bo_get_plane_count(bo) == 1);
    return bo;
}

static int buffer_size(int fd) {
    off_t bytes = lseek(fd, 0, SEEK_END);
    assert(bytes > 0 && bytes <= INT32_MAX);
    return bytes;
}

static void clear_buffer(struct gbm_bo *bo, float value) {
    EGLImage image = eglCreateImage(display, EGL_NO_CONTEXT, EGL_NATIVE_PIXMAP_KHR, bo, NULL);
    assert(image);
    GLuint fb, rb;
    glGenFramebuffers(1, &fb);
    glBindFramebuffer(GL_FRAMEBUFFER, fb);
    glGenRenderbuffers(1, &rb);
    glBindRenderbuffer(GL_RENDERBUFFER, rb);
    bind_image(GL_RENDERBUFFER, image);
    glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, rb);
    assert(glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE);
    glClearColor(value, value, value, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glFinish();
    assert(glGetError() == GL_NO_ERROR);
    glDeleteFramebuffers(1, &fb);
    glDeleteRenderbuffers(1, &rb);
    eglDestroyImage(display, image);
}

static void paint(struct pw_buffer *buf, bool white) {
    struct tiled_frame *frame = buf->user_data;
    if (tiled_yuv) {
        clear_buffer(frame->y_or_rgb, (white ? 235 : 16) / 255.0f);
        clear_buffer(frame->uv, 128 / 255.0f);
    } else {
        clear_buffer(frame->y_or_rgb, white);
    }
    for (int i = 0; i < blocks; ++i) {
        struct spa_data *d = &buf->buffer->datas[i];
        struct gbm_bo *bo = tiled_yuv && i ? frame->uv : frame->y_or_rgb;
        int plane = tiled_yuv ? 0 : i;
        uint32_t offset = gbm_bo_get_offset(bo, plane);
        assert(offset < d->maxsize);
        *d->chunk = (struct spa_chunk){.offset = offset, .size = d->maxsize - offset,
            .stride = gbm_bo_get_stride_for_plane(bo, plane)};
    }
}
#else
static int device;
#endif

static void configure(void *data, uint32_t id, const struct spa_pod *param) {
    if (id != SPA_PARAM_Format || !param)
        return;
    uint8_t storage[512];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(storage, sizeof(storage));
    const struct spa_pod *buffers = spa_pod_builder_add_object(&b,
        SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
        SPA_PARAM_BUFFERS_buffers, SPA_POD_Int(4),
        SPA_PARAM_BUFFERS_blocks, SPA_POD_Int(blocks),
        SPA_PARAM_BUFFERS_size, SPA_POD_Int(size),
        SPA_PARAM_BUFFERS_stride, SPA_POD_Int(stride),
        SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int(1 << SPA_DATA_DmaBuf));
    const struct spa_pod *params[] = {
        buffers,
        spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
            SPA_PARAM_META_type, SPA_POD_Id(SPA_META_VideoTransform),
            SPA_PARAM_META_size, SPA_POD_Int(sizeof(struct spa_meta_videotransform))),
    };
    assert(pw_stream_update_params(stream, params, getenv("MAGE_TEST_ROTATE") ? 2 : 1) >= 0);
}

static void allocate(void *data, struct pw_buffer *buf) {
    assert(buf->buffer->n_datas == (uint32_t)blocks);
#ifdef USE_GBM
    if (modifier) {
        struct tiled_frame *frame = calloc(1, sizeof(*frame));
        assert(frame);
        // Render the NV12 planes separately because NV12 itself is external-only.
        frame->y_or_rgb = tiled_buffer(tiled_yuv ? GBM_FORMAT_R8 : GBM_FORMAT_XRGB8888);
        if (tiled_yuv)
            frame->uv = tiled_buffer(GBM_FORMAT_GR88);
        buf->user_data = frame;
    }
#endif
    for (int i = 0; i < blocks; ++i) {
        struct spa_data *d = &buf->buffer->datas[i];
        d->maxsize = size;
#ifdef USE_GBM
        if (modifier) {
            struct tiled_frame *frame = buf->user_data;
            struct gbm_bo *bo = tiled_yuv && i ? frame->uv : frame->y_or_rgb;
            d->fd = gbm_bo_get_fd_for_plane(bo, tiled_yuv ? 0 : i);
            d->maxsize = buffer_size(d->fd);
        } else {
            const uint64_t linear = 0;
            struct gbm_bo *bo = gbm_bo_create_with_modifiers(gpu, 512, 256, GBM_FORMAT_R8, &linear, 1);
            assert(bo && gbm_bo_get_modifier(bo) == linear && gbm_bo_get_stride(bo) == 512);
            d->fd = gbm_bo_get_fd(bo);
            gbm_bo_destroy(bo);
        }
#else
        int mem = memfd_create("plane", MFD_ALLOW_SEALING | MFD_CLOEXEC);
        assert(mem >= 0 && ftruncate(mem, 131072) == 0);
        assert(fcntl(mem, F_ADD_SEALS, F_SEAL_SHRINK) == 0);
        struct udmabuf_create arg = {.memfd = mem, .flags = UDMABUF_FLAGS_CLOEXEC, .size = 131072};
        d->fd = ioctl(device, UDMABUF_CREATE, &arg);
        close(mem);
#endif
        assert(d->fd >= 0);
        d->type = SPA_DATA_DmaBuf;
        d->flags = SPA_DATA_FLAG_READABLE;
        d->mapoffset = 0;
    }
}

static void release(void *data, struct pw_buffer *buf) {
    for (int i = 0; i < blocks; ++i)
        close(buf->buffer->datas[i].fd);
#ifdef USE_GBM
    if (modifier) {
        struct tiled_frame *frame = buf->user_data;
        gbm_bo_destroy(frame->y_or_rgb);
        if (frame->uv)
            gbm_bo_destroy(frame->uv);
        free(frame);
    }
#endif
}

static void process(void *data) {
    static bool white;
    struct pw_buffer *buf = pw_stream_dequeue_buffer(stream);
    if (!buf)
        return;
    white = !white;
    if (getenv("MAGE_TEST_ROTATE")) {
        struct spa_meta_videotransform *meta = spa_buffer_find_meta_data(
            buf->buffer, SPA_META_VideoTransform, sizeof(*meta));
        assert(meta);
        meta->transform = SPA_META_TRANSFORMATION_90;
    }
#ifdef USE_GBM
    if (modifier) {
        paint(buf, white);
        pw_stream_queue_buffer(stream, buf);
        return;
    }
#endif
    for (int i = 0; i < 2; ++i) {
        struct spa_data *d = &buf->buffer->datas[i];
        unsigned char *p = mmap(NULL, d->maxsize, PROT_WRITE, MAP_SHARED, d->fd, 0);
        assert(p != MAP_FAILED);
        struct dma_buf_sync sync = {.flags = DMA_BUF_SYNC_WRITE};
        assert(ioctl(d->fd, DMA_BUF_IOCTL_SYNC, &sync) == 0);
        int stride = i ? 384 : 352, rows = i ? 120 : 240;
        *d->chunk = (struct spa_chunk){.offset = i ? 32 : 16, .stride = stride, .size = stride * rows};
        memset(p, 0xaa, d->maxsize);
        for (int row = 0; row < rows; ++row)
            memset(p + d->chunk->offset + row * stride, i ? 128 : white ? 235 : 16, 320);
        sync.flags |= DMA_BUF_SYNC_END;
        assert(ioctl(d->fd, DMA_BUF_IOCTL_SYNC, &sync) == 0);
        munmap(p, d->maxsize);
    }
    pw_stream_queue_buffer(stream, buf);
}

static void tick(void *data, uint64_t expirations) {
    if (pw_stream_get_state(stream, NULL) == PW_STREAM_STATE_STREAMING)
        pw_stream_trigger_process(stream);
}

int main(int argc, char **argv) {
    assert(argc == 2);
#ifdef USE_GBM
    int render = open(getenv("MAGE_TEST_RENDER_NODE"), O_RDWR | O_CLOEXEC);
    assert(render >= 0);
    gpu = gbm_create_device(render);
    assert(gpu);
#else
    device = open("/dev/udmabuf", O_RDWR | O_CLOEXEC);
    assert(device >= 0);
#endif
    pw_init(NULL, NULL);
    struct pw_main_loop *main = pw_main_loop_new(NULL);
    struct pw_loop *loop = pw_main_loop_get_loop(main);
    const struct pw_stream_events events = {
        .version = PW_VERSION_STREAM_EVENTS, .param_changed = configure,
        .add_buffer = allocate, .remove_buffer = release, .process = process,
    };
    stream = pw_stream_new_simple(loop, argv[1], pw_properties_new(
        PW_KEY_NODE_NAME, argv[1], PW_KEY_MEDIA_CLASS, "Video/Source", NULL), &events, NULL);
    uint8_t storage[512];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(storage, sizeof(storage));
    struct spa_video_info_raw info = {
        .format = SPA_VIDEO_FORMAT_NV12, .size = {320, 240}, .framerate = {3, 1},
        .flags = SPA_VIDEO_FLAG_MODIFIER, .modifier = 0,
        .color_range = SPA_VIDEO_COLOR_RANGE_16_235, .color_matrix = SPA_VIDEO_COLOR_MATRIX_BT601,
    };
#ifdef USE_GBM
    const char *tiled = getenv("MAGE_TEST_TILED");
    const char *yuv = getenv("MAGE_TEST_TILED_YUV");
    tiled_yuv = yuv && !strcmp(yuv, "1");
    assert(!tiled_yuv || (tiled && *tiled));
    if (tiled && *tiled) {
        char *end;
        modifier = strtoull(tiled, &end, 16);
        assert(modifier && !*end);
        init_renderer();
        struct gbm_bo *bo = tiled_buffer(tiled_yuv ? GBM_FORMAT_R8 : GBM_FORMAT_XRGB8888);
        blocks = tiled_yuv ? 2 : gbm_bo_get_plane_count(bo);
        stride = gbm_bo_get_stride(bo);
        int fd = gbm_bo_get_fd(bo);
        assert(fd >= 0);
        size = buffer_size(fd);
        assert(blocks > 0 && stride > 0 && size > 0);
        close(fd);
        gbm_bo_destroy(bo);
        info.modifier = modifier;
        if (!tiled_yuv) {
            info.format = SPA_VIDEO_FORMAT_BGRx;
            info.color_range = SPA_VIDEO_COLOR_RANGE_0_255;
            info.color_matrix = SPA_VIDEO_COLOR_MATRIX_RGB;
        }
    }
#endif
    const char *hdr = getenv("MAGE_TEST_HDR");
    if (hdr) {
        assert(info.format == SPA_VIDEO_FORMAT_NV12);
        assert(!strcmp(hdr, "PQ") || !strcmp(hdr, "HLG"));
        info.color_matrix = SPA_VIDEO_COLOR_MATRIX_BT2020;
        info.color_primaries = SPA_VIDEO_COLOR_PRIMARIES_BT2020;
        info.transfer_function = !strcmp(hdr, "PQ") ? SPA_VIDEO_TRANSFER_SMPTE2084
                                                    : SPA_VIDEO_TRANSFER_ARIB_STD_B67;
    }
    const struct spa_pod *fmt;
    if (getenv("MAGE_TEST_MODIFIER_LIST")) {
        fmt = spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat,
            SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video),
            SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
            SPA_FORMAT_VIDEO_format, SPA_POD_Id(info.format),
            SPA_FORMAT_VIDEO_size, SPA_POD_Rectangle(&info.size),
            SPA_FORMAT_VIDEO_framerate, SPA_POD_Fraction(&info.framerate),
            SPA_FORMAT_VIDEO_colorRange, SPA_POD_Id(info.color_range),
            SPA_FORMAT_VIDEO_colorMatrix, SPA_POD_Id(info.color_matrix),
            SPA_FORMAT_VIDEO_transferFunction, SPA_POD_Id(info.transfer_function),
            SPA_FORMAT_VIDEO_colorPrimaries, SPA_POD_Id(info.color_primaries),
            SPA_FORMAT_VIDEO_modifier, SPA_POD_CHOICE_ENUM_Long(3,
                (int64_t)-1, (int64_t)-1, (int64_t)info.modifier));
    } else {
        fmt = spa_format_video_raw_build(&b, SPA_PARAM_EnumFormat, &info);
    }
    assert(fmt);
    assert(pw_stream_connect(stream, PW_DIRECTION_OUTPUT, PW_ID_ANY,
        PW_STREAM_FLAG_DRIVER | PW_STREAM_FLAG_ALLOC_BUFFERS, &fmt, 1) >= 0);
    struct spa_source *timer = pw_loop_add_timer(loop, tick, NULL);
    struct timespec period = {.tv_nsec = 333333333};
    pw_loop_update_timer(loop, timer, &period, &period, false);
    return pw_main_loop_run(main);
}
