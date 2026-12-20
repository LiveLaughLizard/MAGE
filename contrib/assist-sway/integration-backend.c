// Linked only into the disposable headless test build. No client request
// triggers approval. The test owns the seat, output and only mapped window.
#include "live.h"
#include <assert.h>
#include <stdio.h>
#include <time.h>
#include <wlr/backend/headless.h>
#include <wlr/backend/multi.h>
#include <wlr/interfaces/wlr_pointer.h>
#include <wlr/types/wlr_cursor.h>
#include "sway/input/cursor.h"
#include "sway/input/input-manager.h"
#include "sway/server.h"
#include "util.h"

#ifdef NDEBUG
#error The test backend requires assertions.
#endif

static struct wl_event_source *timer;
static struct wlr_pointer *pointer;
static unsigned int consumed;

static bool consume(const struct assist_authority *authority,
		const struct assist_review *review) {
	assert(review->proposal == 3 && !consumed);
	++consumed;
	return true;
}

static void move(void) {
	struct wlr_pointer_motion_absolute_event event = {
		.pointer = pointer, .time_msec = get_current_time_in_msec(),
		.x = 0.5, .y = 0.5,
	};
	wl_signal_emit_mutable(&pointer->events.motion_absolute, &event);
	wl_signal_emit_mutable(&pointer->events.frame, pointer);
}

static int exercise(void *data) {
	struct sway_seat *seat = input_manager_get_default_seat();
	struct wlr_surface *surface = seat->wlr_seat->keyboard_state.focused_surface;
	if (!surface) {
		assert(wl_event_source_timer_update(timer, 20) == 0);
		return 0;
	}
	move();
	struct wl_signal revoked;
	wl_signal_init(&revoked);
	struct assist_authority authority = { .revoked = &revoked, .consume = consume };
	struct timespec now;
	clock_gettime(CLOCK_MONOTONIC, &now);
	struct assist_review review = {
		.session = 1, .frame = 1, .proposal = 1, .epoch = assist_epoch(),
		.expires_ms = (uint64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000 + 5000,
		.seat = seat, .surface = surface,
		.x = seat->cursor->cursor->x, .y = seat->cursor->cursor->y,
	};
	struct wlr_surface *hit = NULL;
	// Keyboard focus can precede the first committed scene transaction.
	node_at_coords(seat, review.x, review.y, &hit, &review.sx, &review.sy);
	if (hit != surface || seat->wlr_seat->pointer_state.focused_surface != surface) {
		assert(wl_event_source_timer_update(timer, 20) == 0);
		return 0;
	}
	assert(assist_review_click(&authority, &review));
	// Even unchanged coordinates must invalidate review through Sway's activity hook.
	move();
	assert(review.epoch != assist_epoch());
	assert(!assist_approve_click(&authority, 1) && !consumed);
	review.epoch = assist_epoch();
	review.frame = review.proposal = 2;
	assert(assist_review_click(&authority, &review));
	wl_signal_emit_mutable(&revoked, NULL);
	assert(!assist_approve_click(&authority, 2) && !consumed);
	review.epoch = assist_epoch();
	review.frame = review.proposal = 3;
	assert(assist_review_click(&authority, &review));
	assert(assist_approve_click(&authority, 3) && consumed == 1);
	assert(!assist_approve_click(&authority, 3));
	fprintf(stderr, "Activity, revocation and replay blocked. Fresh approval consumed once.\n");
	wl_event_source_remove(timer);
	return 0;
}

static void require_headless(struct wlr_backend *backend, void *data) {
	assert(wlr_backend_is_headless(backend));
}

void integration_start(void) {
	assert(!server.session && wlr_backend_is_multi(server.backend));
	wlr_multi_for_each_backend(server.backend, require_headless, NULL);
	static const struct wlr_pointer_impl impl = { .name = "test" };
	static struct wlr_pointer device;
	pointer = &device;
	wlr_pointer_init(pointer, &impl, "test");
	wl_signal_emit_mutable(&server.backend->events.new_input, &pointer->base);
	timer = wl_event_loop_add_timer(server.wl_event_loop, exercise, NULL);
	assert(timer && wl_event_source_timer_update(timer, 20) == 0);
}
