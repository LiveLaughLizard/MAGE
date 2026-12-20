#define _GNU_SOURCE
#include "guard.h"
#include "live.h"
#include <assert.h>
#include <drm_fourcc.h>
#include <linux/input-event-codes.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
#include <wayland-client.h>
#include <wlr/types/wlr_cursor.h>
#include <wlr/types/wlr_shm.h>
#include <sway/server.h>

// In-process wlroots fixture. No named Wayland socket, backend or input device.
struct sway_server server;
static struct sway_seat seat;
static struct sway_node node = {.type = N_CONTAINER};
static struct sway_seatop_impl op;
static struct wlr_surface *target;
static struct wl_display *client;
static struct wl_compositor *compositor;
static struct wl_shm *shm;
static struct wl_seat *client_seat;
static int buttons, frames, consumed;
static bool permit, cancel;
static struct wl_signal stop;

const struct sway_seatop_impl *assist_default_op(void) {
	return &op;
}

bool seat_is_input_allowed(struct sway_seat *s, struct wlr_surface *surface) {
	return s == &seat && surface == target;
}

struct sway_node *node_at_coords(struct sway_seat *s, double x, double y,
		struct wlr_surface **surface, double *sx, double *sy) {
	assert(s == &seat && x == 10 && y == 20);
	*surface = target;
	*sx = 1;
	*sy = 2;
	return &node;
}

static void global(void *data, struct wl_registry *r, uint32_t name,
		const char *interface, uint32_t version) {
	(void)data;
	(void)version;
	if (!strcmp(interface, "wl_compositor")) {
		compositor = wl_registry_bind(r, name, &wl_compositor_interface, 4);
	} else if (!strcmp(interface, "wl_seat")) {
		client_seat = wl_registry_bind(r, name, &wl_seat_interface, 5);
	} else if (!strcmp(interface, "wl_shm")) {
		shm = wl_registry_bind(r, name, &wl_shm_interface, 1);
	}
}

static void enter(void *data, struct wl_pointer *p, uint32_t serial,
		struct wl_surface *surface, wl_fixed_t x, wl_fixed_t y) {
	(void)p;
	(void)serial;
	assert(surface == data && x == wl_fixed_from_int(1) && y == wl_fixed_from_int(2));
}

static void button(void *data, struct wl_pointer *p, uint32_t serial,
		uint32_t time, uint32_t code, uint32_t state) {
	(void)data;
	(void)p;
	(void)serial;
	(void)time;
	assert(code == BTN_LEFT && buttons == frames);
	assert(state == (buttons ? WL_POINTER_BUTTON_STATE_RELEASED : WL_POINTER_BUTTON_STATE_PRESSED));
	++buttons;
}

static void frame(void *data, struct wl_pointer *p) {
	(void)data;
	(void)p;
	if (buttons) {
		++frames;
	}
}

static void pump(void) {
	assert(wl_display_flush(client) >= 0);
	assert(wl_event_loop_dispatch(server.wl_event_loop, 0) == 0);
	wl_display_flush_clients(server.wl_display);
	assert(wl_display_dispatch(client) >= 0);
}

// This is strictly a test double, not a portal or a production authority.
static bool consume(const struct assist_authority *a, const struct assist_review *r) {
	assert(a->revoked == &stop && r->session == 3 && r->frame == 7);
	assert(!assist_approve_click(a, r->proposal));
	++consumed;
	if (cancel) {
		wl_signal_emit_mutable(&stop, NULL);
	}
	return permit;
}

int main(void) {
	int fd[2];
	assert(socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, fd) == 0);
	server.wl_display = wl_display_create();
	server.wl_event_loop = wl_display_get_event_loop(server.wl_display);
	server.dirty_nodes = &(list_t){0};
	assert(wl_client_create(server.wl_display, fd[0]));
	client = wl_display_connect_to_fd(fd[1]);
	assert(client && wlr_compositor_create(server.wl_display, 5, NULL));
	uint32_t format = WL_SHM_FORMAT_ARGB8888;
	uint32_t formats[] = {DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB8888};
	assert(wlr_shm_create(server.wl_display, 1, formats, 2));
	struct wlr_seat *wlr = wlr_seat_create(server.wl_display, "test");
	wlr_seat_set_capabilities(wlr, WL_SEAT_CAPABILITY_POINTER | WL_SEAT_CAPABILITY_KEYBOARD);
	struct wl_registry *registry = wl_display_get_registry(client);
	wl_registry_add_listener(registry, &(struct wl_registry_listener){.global = global}, NULL);
	pump();
	assert(compositor && client_seat && shm);
	struct wl_surface *surface = wl_compositor_create_surface(compositor);
	struct wl_pointer *pointer = wl_seat_get_pointer(client_seat);
	wl_pointer_add_listener(pointer, &(struct wl_pointer_listener){
		.enter = enter, .button = button, .frame = frame,
	}, surface);
	int mem = memfd_create("test", MFD_CLOEXEC);
	assert(mem >= 0 && ftruncate(mem, 256) == 0);
	struct wl_shm_pool *pool = wl_shm_create_pool(shm, mem, 256);
	close(mem);
	struct wl_buffer *buffer = wl_shm_pool_create_buffer(pool, 0, 8, 8, 32, format);
	wl_surface_attach(surface, buffer, 0, 0);
	wl_surface_commit(surface);
	assert(wl_display_flush(client) >= 0);
	assert(wl_event_loop_dispatch(server.wl_event_loop, 0) == 0);
	struct wl_client *peer = wl_client_from_link(wl_display_get_client_list(server.wl_display)->next);
	target = wlr_surface_from_resource(wl_client_get_object(peer, wl_proxy_get_id((void *)surface)));
	assert(wlr_surface_set_role(target, &(struct wlr_surface_role){
		.name = "fixture", .no_object = true,
	}, NULL, 0));
	wlr_surface_map(target);
	wlr_seat_pointer_notify_enter(wlr, target, 1, 2);
	wlr_seat_keyboard_notify_enter(wlr, target, NULL, 0, NULL);
	pump();
	seat = (struct sway_seat){
		.wlr_seat = wlr, .seatop_impl = &op, .has_focus = true,
		.cursor = &(struct sway_cursor){.cursor = &(struct wlr_cursor){.x = 10, .y = 20}},
	};
	wl_signal_init(&stop);
	struct assist_authority a = {.revoked = &stop, .consume = consume};
	struct timespec now;
	assert(clock_gettime(CLOCK_MONOTONIC, &now) == 0);
	struct assist_review r = {
		.session = 3, .frame = 7, .proposal = 1, .epoch = assist_epoch(),
		.expires_ms = (uint64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000 + 5000,
		.seat = &seat, .surface = target, .x = 10, .y = 20, .sx = 1, .sy = 2,
	};
	assert(!assist_review_click(NULL, &r));
	assert(assist_review_click(&a, &r));
	assert(!assist_approve_click(&a, 1) && consumed == 1);
	permit = true;
	++r.proposal;
	assert(!assist_review_click(&a, &r));
	r.epoch = assist_epoch();
	assert(assist_review_click(&a, &r));
	assist_invalidate();
	assert(!assist_approve_click(&a, 2));
	++r.proposal;
	r.epoch = assist_epoch();
	assert(assist_review_click(&a, &r));
	wl_signal_emit_mutable(&stop, NULL);
	assert(!assist_approve_click(&a, 3));
	++r.proposal;
	r.epoch = assist_epoch();
	assert(assist_review_click(&a, &r));
	cancel = true;
	assert(!assist_approve_click(&a, 4) && consumed == 2);
	cancel = false;
	++r.proposal;
	r.epoch = assist_epoch();
	assert(assist_review_click(&a, &r));
	wl_surface_commit(surface);
	assert(wl_display_flush(client) >= 0);
	assert(wl_event_loop_dispatch(server.wl_event_loop, 0) == 0);
	assert(!assist_approve_click(&a, 5));
	assert(!assist_review_click(&a, &r));
	++r.proposal;
	assert(assist_review_click(&a, &r));
	assert(!assist_approve_click(&a, 5));
	assert(assist_approve_click(&a, 6));
	assert(!assist_approve_click(&a, 6));
	pump();
	assert(consumed == 3 && buttons == 2 && frames == 2);
	++r.proposal;
	r.epoch = assist_epoch();
	assert(assist_review_click(&a, &r));
	server.dirty_nodes->length = 1;
	assert(!assist_approve_click(&a, 7));
	server.dirty_nodes->length = 0;
	assert(!assist_approve_click(&a, 7));
	++r.proposal;
	r.epoch = assist_epoch();
	r.expires_ms = 1;
	assert(!assist_review_click(&a, &r));
	assert(clock_gettime(CLOCK_MONOTONIC, &now) == 0);
	r.expires_ms = (uint64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000 + 50;
	assert(assist_review_click(&a, &r));
	usleep(60000);
	assert(wl_event_loop_dispatch(server.wl_event_loop, 0) == 0);
	assert(wl_list_empty(&stop.listener_list) && !assist_approve_click(&a, 8));
	assert(consumed == 3);
	wl_buffer_destroy(buffer);
	wl_shm_pool_destroy(pool);
	wl_pointer_release(pointer);
	wl_surface_destroy(surface);
	wl_registry_destroy(registry);
	wl_seat_release(client_seat);
	wl_compositor_destroy(compositor);
	wl_shm_destroy(shm);
	wl_display_disconnect(client);
	wl_display_destroy_clients(server.wl_display);
	wl_display_destroy(server.wl_display);
	puts("Private wlroots client received one primary press/frame and release/frame.");
	return 0;
}
