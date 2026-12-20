#include <pipewire/pipewire.h>
#include <spa/param/buffers.h>
#include <spa/pod/builder.h>
#include <xf86drm.h>
#include <drm.h>
#include <fcntl.h>
#include <unistd.h>
#include <limits.h>

static int render_from(int *next) {
    while (*next < 192) {
        char path[40];
        snprintf(path, sizeof path, "/dev/dri/renderD%d", (*next)++);
        int fd = open(path, O_RDWR | O_CLOEXEC);
        if (fd >= 0) return fd;
    }
    return -1;
}

int mage_render(void) {
    int next = 128;
    return render_from(&next);
}

int mage_configure(struct pw_stream *stream, int planes) {
    uint8_t data[1024];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(data, sizeof data);
    const struct spa_pod *params[] = {
        spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
            SPA_PARAM_BUFFERS_blocks, SPA_POD_Int(planes + 2),
            SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int(1 << SPA_DATA_DmaBuf),
            SPA_PARAM_BUFFERS_metaType, SPA_POD_CHOICE_FLAGS_Int(1 << SPA_META_SyncTimeline)),
        spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
            SPA_PARAM_BUFFERS_blocks, SPA_POD_Int(planes),
            SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int(1 << SPA_DATA_DmaBuf)),
        spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
            SPA_PARAM_META_type, SPA_POD_Id(SPA_META_SyncTimeline),
            SPA_PARAM_META_size, SPA_POD_Int(sizeof(struct spa_meta_sync_timeline)),
            SPA_PARAM_META_features, SPA_POD_Int(SPA_META_FEATURE_SYNC_TIMELINE_RELEASE)),
        spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
            SPA_PARAM_META_type, SPA_POD_Id(SPA_META_VideoTransform),
            SPA_PARAM_META_size, SPA_POD_Int(sizeof(struct spa_meta_videotransform)))
    };
    return pw_stream_update_params(stream, params, 4);
}

// An acquire and a release descriptor follow the image planes, in that order.
// Never map either descriptor or acknowledge an unfinished producer write.
int mage_acquire(struct spa_buffer *buf, int *render, uint32_t *release, uint64_t *point) {
    struct spa_meta_sync_timeline *sync = NULL;
    if (buf->n_metas && !buf->metas) return -1;
    for (uint32_t i = 0; i < buf->n_metas; ++i) {
        struct spa_meta *m = &buf->metas[i];
        if (m->type != SPA_META_SyncTimeline) continue;
        if (sync || !m->data || m->size != sizeof(*sync)) return -1;
        sync = m->data;
    }
    if (!sync) return 0;
    if (!buf->datas) return -1;
    if (buf->n_datas < 3 || !sync->acquire_point || !sync->release_point ||
        (sync->flags & ~SPA_META_SYNC_TIMELINE_UNSCHEDULED_RELEASE)) return -1;
    struct spa_data *a = &buf->datas[buf->n_datas - 2], *r = a + 1;
    for (uint32_t i = 0; i < buf->n_datas - 2; ++i)
        if (buf->datas[i].type != SPA_DATA_DmaBuf) return -1;
    if (a->type != SPA_DATA_SyncObj || r->type != SPA_DATA_SyncObj ||
        a->fd < 0 || a->fd > INT_MAX || r->fd < 0 || r->fd > INT_MAX) return -1;
    int next = 128, fd;
    uint32_t acquire = 0, handle = 0;
    for (;;) {
        fd = render_from(&next);
        if (fd < 0) return -1;
        uint64_t timelines = 0;
        if (!drmGetCap(fd, DRM_CAP_SYNCOBJ_TIMELINE, &timelines) && timelines &&
            !drmSyncobjFDToHandle(fd, a->fd, &acquire) &&
            !drmSyncobjFDToHandle(fd, r->fd, &handle)) break;
        close(fd);
    }
    struct timespec now;
    uint64_t value = sync->acquire_point;
    if (clock_gettime(CLOCK_MONOTONIC, &now) ||
        drmSyncobjTimelineWait(fd, &acquire, &value, 1,
            now.tv_sec * INT64_C(1000000000) + now.tv_nsec + 250000000,
            DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT, NULL)) {
        close(fd);
        return -1;
    }
    *render = fd;
    *release = handle;
    *point = sync->release_point;
    return 2;
}

int mage_release(struct spa_buffer *buf, int fd, uint32_t handle, uint64_t point) {
    int result = drmSyncobjTimelineSignal(fd, &handle, &point, 1);
    if (!result) {
        struct spa_meta_sync_timeline *sync =
            spa_buffer_find_meta_data(buf, SPA_META_SyncTimeline, sizeof(*sync));
        sync->flags &= ~SPA_META_SYNC_TIMELINE_UNSCHEDULED_RELEASE;
    }
    close(fd);
    return result;
}
