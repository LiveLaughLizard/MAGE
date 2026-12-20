// Exercise both DRM timelines on a private PipeWire link with linear NV12.
#define _GNU_SOURCE
#include <assert.h>
#include <fcntl.h>
#include <gbm.h>
#include <linux/dma-buf.h>
#include <pipewire/pipewire.h>
#include <spa/param/video/format-utils.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <xf86drm.h>

static struct pw_stream *stream;
static struct pw_loop *loop;
static struct spa_source *finish_timer;
static struct gbm_device *gpu;
static int render;
static struct pw_buffer *pending;

struct timelines {
    uint32_t acquire, release;
    uint64_t acquire_point, release_point;
};

static void configure(void *data, uint32_t id, const struct spa_pod *param) {
    if (id != SPA_PARAM_Format || !param)
        return;
    uint8_t storage[512];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(storage, sizeof(storage));
    const struct spa_pod *params[] = {
        spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
            SPA_PARAM_BUFFERS_buffers, SPA_POD_Int(2),
            SPA_PARAM_BUFFERS_blocks, SPA_POD_Int(4),
            SPA_PARAM_BUFFERS_size, SPA_POD_Int(131072),
            SPA_PARAM_BUFFERS_stride, SPA_POD_Int(352),
            SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int(1 << SPA_DATA_DmaBuf),
            SPA_PARAM_BUFFERS_metaType, SPA_POD_CHOICE_FLAGS_Int(1 << SPA_META_SyncTimeline)),
        spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
            SPA_PARAM_META_type, SPA_POD_Id(SPA_META_SyncTimeline),
            SPA_PARAM_META_size, SPA_POD_Int(sizeof(struct spa_meta_sync_timeline)),
            SPA_PARAM_META_features, SPA_POD_Int(SPA_META_FEATURE_SYNC_TIMELINE_RELEASE)),
    };
    assert(pw_stream_update_params(stream, params, 2) >= 0);
}

static void timeline(struct spa_data *d, uint32_t *handle) {
    int fd;
    assert(drmSyncobjCreate(render, 0, handle) == 0);
    assert(drmSyncobjHandleToFD(render, *handle, &fd) == 0);
    d->fd = fd;
    d->type = SPA_DATA_SyncObj;
    d->flags = SPA_DATA_FLAG_READWRITE;
    d->mapoffset = d->maxsize = 0;
    *d->chunk = (struct spa_chunk){0};
}

static void allocate(void *data, struct pw_buffer *buf) {
    assert(buf->buffer->n_datas == 4);
    for (int i = 0; i < 2; ++i) {
        struct spa_data *d = &buf->buffer->datas[i];
        const uint64_t linear = 0;
        struct gbm_bo *bo = gbm_bo_create_with_modifiers(gpu, 512, 256, GBM_FORMAT_R8, &linear, 1);
        assert(bo && gbm_bo_get_modifier(bo) == linear && gbm_bo_get_stride(bo) == 512);
        d->fd = gbm_bo_get_fd(bo);
        gbm_bo_destroy(bo);
        assert(d->fd >= 0);
        d->type = SPA_DATA_DmaBuf;
        d->flags = SPA_DATA_FLAG_READABLE;
        d->maxsize = 131072;
        d->mapoffset = 0;
    }
    struct timelines *t = calloc(1, sizeof(*t));
    assert(t);
    buf->user_data = t;
    timeline(&buf->buffer->datas[2], &t->acquire);
    timeline(&buf->buffer->datas[3], &t->release);
}

static void release(void *data, struct pw_buffer *buf) {
    if (pending == buf)
        pending = NULL;
    struct timelines *t = buf->user_data;
    drmSyncobjDestroy(render, t->acquire);
    drmSyncobjDestroy(render, t->release);
    free(t);
    for (int i = 0; i < 4; ++i)
        close(buf->buffer->datas[i].fd);
}

// Finish writing after the consumer has had a chance to start its acquire wait.
static void finish(void *data, uint64_t expirations) {
    if (!pending)
        return;
    struct timelines *t = pending->user_data;
    bool white = t->acquire_point % 2 == 0;
    for (int i = 0; i < 2; ++i) {
        struct spa_data *d = &pending->buffer->datas[i];
        unsigned char *p = mmap(NULL, d->maxsize, PROT_WRITE, MAP_SHARED, d->fd, 0);
        assert(p != MAP_FAILED);
        struct dma_buf_sync sync = {.flags = DMA_BUF_SYNC_WRITE};
        assert(ioctl(d->fd, DMA_BUF_IOCTL_SYNC, &sync) == 0);
        memset(p, 0xaa, d->maxsize);
        for (int row = 0; row < (i ? 120 : 240); ++row)
            memset(p + d->chunk->offset + row * d->chunk->stride, i ? 128 : white ? 235 : 16, 320);
        sync.flags |= DMA_BUF_SYNC_END;
        assert(ioctl(d->fd, DMA_BUF_IOCTL_SYNC, &sync) == 0);
        munmap(p, d->maxsize);
    }
    assert(drmSyncobjTimelineSignal(render, &t->acquire, &t->acquire_point, 1) == 0);
    pending = NULL;
}

static void process(void *data) {
    if (pending)
        return;
    struct pw_buffer *buf = pw_stream_dequeue_buffer(stream);
    if (!buf)
        return;
    struct timelines *t = buf->user_data;
    struct spa_meta_sync_timeline *meta =
        spa_buffer_find_meta_data(buf->buffer, SPA_META_SyncTimeline, sizeof(*meta));
    assert(meta);
    // The test cannot see white until a previously black buffer has been released.
    if (t->release_point) {
        assert(!(meta->flags & SPA_META_SYNC_TIMELINE_UNSCHEDULED_RELEASE));
        assert(drmSyncobjTimelineWait(render, &t->release, &t->release_point, 1, 0, 0, NULL) == 0);
    }
    // Distinct values catch a consumer using the acquire point for both operations.
    ++t->acquire_point;
    t->release_point += 2;
    *meta = (struct spa_meta_sync_timeline){
        .flags = SPA_META_SYNC_TIMELINE_UNSCHEDULED_RELEASE,
        .acquire_point = t->acquire_point, .release_point = t->release_point,
    };
    for (int i = 0; i < 2; ++i) {
        int stride = i ? 384 : 352, rows = i ? 120 : 240;
        *buf->buffer->datas[i].chunk = (struct spa_chunk){
            .offset = i ? 32 : 16, .stride = stride, .size = stride * rows,
        };
    }
    pending = buf;
    assert(pw_stream_queue_buffer(stream, buf) >= 0);
    struct timespec delay = {.tv_nsec = 50000000};
    assert(pw_loop_update_timer(loop, finish_timer, &delay, NULL, false) >= 0);
}

static void tick(void *data, uint64_t expirations) {
    if (pw_stream_get_state(stream, NULL) == PW_STREAM_STATE_STREAMING)
        pw_stream_trigger_process(stream);
}

int main(int argc, char **argv) {
    assert(argc == 2);
    render = open(getenv("MAGE_TEST_RENDER_NODE"), O_RDWR | O_CLOEXEC);
    assert(render >= 0);
    gpu = gbm_create_device(render);
    assert(gpu);
    pw_init(NULL, NULL);
    struct pw_main_loop *main = pw_main_loop_new(NULL);
    loop = pw_main_loop_get_loop(main);
    finish_timer = pw_loop_add_timer(loop, finish, NULL);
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
    const struct spa_pod *fmt = spa_format_video_raw_build(&b, SPA_PARAM_EnumFormat, &info);
    assert(pw_stream_connect(stream, PW_DIRECTION_OUTPUT, PW_ID_ANY,
        PW_STREAM_FLAG_DRIVER | PW_STREAM_FLAG_ALLOC_BUFFERS, &fmt, 1) >= 0);
    struct spa_source *timer = pw_loop_add_timer(loop, tick, NULL);
    struct timespec period = {.tv_nsec = 333333333};
    pw_loop_update_timer(loop, timer, &period, &period, false);
    return pw_main_loop_run(main);
}
