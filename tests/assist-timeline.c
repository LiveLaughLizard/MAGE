// nix-shell --run 'out=$(mktemp) && cc -pthread tests/assist-timeline.c src/assist/portal/pixels/timeline.c $(pkg-config --cflags --libs libpipewire-0.3 libdrm gbm) -o "$out" && "$out"'
#include <assert.h>
#include <fcntl.h>
#include <limits.h>
#include <pipewire/pipewire.h>
#include <pthread.h>
#include <stdio.h>
#include <unistd.h>
#include <xf86drm.h>

int mage_acquire(struct spa_buffer *, int *, uint32_t *, uint64_t *);
int mage_release(struct spa_buffer *, int, uint32_t, uint64_t);

static int fd;
static uint32_t acquire, release;
static struct spa_meta_sync_timeline sync_meta = {
    .flags = SPA_META_SYNC_TIMELINE_UNSCHEDULED_RELEASE,
    .acquire_point = (1ULL << 32) + 3,
    .release_point = (1ULL << 32) + 7,
};

static int64_t now_ms(void) {
    struct timespec ts;
    assert(clock_gettime(CLOCK_MONOTONIC, &ts) == 0);
    return ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static uint64_t current(uint32_t handle) {
    uint64_t point;
    assert(drmSyncobjQuery(fd, &handle, &point, 1) == 0);
    return point;
}

static void *producer(void *unused) {
    (void)unused;
    usleep(50000);
    assert(current(release) == 0);
    uint64_t point = sync_meta.acquire_point;
    assert(drmSyncobjTimelineSignal(fd, &acquire, &point, 1) == 0);
    return NULL;
}

int main(void) {
    fd = open("/dev/dri/renderD128", O_RDWR | O_CLOEXEC);
    assert(fd >= 0);
    int a, r;
    assert(drmSyncobjCreate(fd, 0, &acquire) == 0);
    assert(drmSyncobjCreate(fd, 0, &release) == 0);
    assert(drmSyncobjHandleToFD(fd, acquire, &a) == 0);
    assert(drmSyncobjHandleToFD(fd, release, &r) == 0);
    struct spa_data data[] = {
        { .type = SPA_DATA_DmaBuf },
        { .type = SPA_DATA_SyncObj, .fd = a },
        { .type = SPA_DATA_SyncObj, .fd = r },
    };
    struct spa_meta meta = {
        .type = SPA_META_SyncTimeline, .data = &sync_meta, .size = sizeof sync_meta,
    };
    struct spa_buffer buf = { .n_metas = 1, .metas = &meta, .n_datas = 3, .datas = data };
    int render = -1;
    uint32_t handle = 0;
    uint64_t point = 0;

    // An unsubmitted write must time out without acknowledging the buffer.
    int64_t start = now_ms();
    assert(mage_acquire(&buf, &render, &handle, &point) == -1);
    assert(now_ms() - start >= 240);
    assert(current(release) == 0 && render == -1);
    assert(sync_meta.flags == SPA_META_SYNC_TIMELINE_UNSCHEDULED_RELEASE);

    pthread_t thread;
    start = now_ms();
    assert(pthread_create(&thread, NULL, producer, NULL) == 0);
    assert(mage_acquire(&buf, &render, &handle, &point) == 2);
    assert(now_ms() - start >= 45);
    assert(current(acquire) == sync_meta.acquire_point);
    assert(pthread_join(thread, NULL) == 0);
    assert(current(release) == 0 && point == sync_meta.release_point);
    assert(sync_meta.flags == SPA_META_SYNC_TIMELINE_UNSCHEDULED_RELEASE);
    assert(mage_release(&buf, render, handle, point) == 0);
    assert(current(release) == sync_meta.release_point && sync_meta.flags == 0);

    // Keep the acquire point ready so a timeout cannot mask malformed blocks.
    buf.n_datas = 2;
    assert(mage_acquire(&buf, &render, &handle, &point) == -1);
    buf.n_datas = 3;
    for (int i = 1; i <= 2; ++i) {
        struct spa_data saved = data[i];
        data[i].type = SPA_DATA_DmaBuf;
        assert(mage_acquire(&buf, &render, &handle, &point) == -1);
        data[i] = saved;
        data[i].fd = -1;
        assert(mage_acquire(&buf, &render, &handle, &point) == -1);
        data[i].fd = (1LL << 32) + saved.fd;
        assert(mage_acquire(&buf, &render, &handle, &point) == -1);
        data[i] = saved;
    }
    meta.size--;
    assert(mage_acquire(&buf, &render, &handle, &point) == -1);
    close(a);
    close(r);
    close(fd);
    puts("Delayed acquire, release ordering, timeout and malformed blocks passed.");
}
