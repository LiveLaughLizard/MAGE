#define _POSIX_C_SOURCE 200809L
#include "live.h"
#include "guard.h"
#include <linux/input-event-codes.h>
#include <time.h>
#include <wlr/backend/session.h>
#include <wlr/types/wlr_keyboard.h>
#include <sway/server.h>

// Defined beside Sway's private seatop_impl, not supplied by the caller.
const struct sway_seatop_impl *assist_default_op(void);

static uint64_t epoch = 1, last_proposal;
static struct assist_click click;
static struct assist_review pending;
static const struct assist_authority *owner;
static struct wl_event_source *timer;
static struct wl_listener revoked, pointer, keyboard, touch, active, session_destroy;
static bool watching_session, consuming;

uint64_t assist_epoch(void) {
	return epoch;
}

void assist_invalidate(void) {
	if (epoch) {
		++epoch;
	}
	assist_revoke(&click);
}

static void cleanup(void) {
	wl_list_remove(&revoked.link);
	wl_list_remove(&pointer.link);
	wl_list_remove(&keyboard.link);
	wl_list_remove(&touch.link);
	if (watching_session) {
		wl_list_remove(&active.link);
		wl_list_remove(&session_destroy.link);
	}
	if (timer) {
		wl_event_source_remove(timer);
		timer = NULL;
	}
	owner = NULL;
	pending = (struct assist_review){0};
	click = (struct assist_click){0};
}

static void invalidate(struct wl_listener *listener, void *data) {
	(void)listener;
	(void)data;
	assist_invalidate();
}

static void watch(struct wl_signal *signal, struct wl_listener *listener) {
	listener->notify = invalidate;
	wl_signal_add(signal, listener);
}

static int expire(void *data) {
	(void)data;
	assist_invalidate();
	return 0;
}

static uint64_t now_ms(void) {
	struct timespec t;
	if (clock_gettime(CLOCK_MONOTONIC, &t) != 0) {
		return UINT64_MAX;
	}
	return (uint64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static bool ready(const struct assist_review *r) {
	struct wlr_seat *seat = r->seat->wlr_seat;
	struct wlr_seat_client *client = seat->pointer_state.focused_client;
	struct wlr_keyboard *keyboard_device = wlr_seat_get_keyboard(seat);
	return epoch && epoch == r->epoch && !server.session_lock.lock &&
		(!server.session || server.session->active) &&
		!server.pending_transaction && !server.queued_transaction &&
		server.dirty_nodes && !server.dirty_nodes->length &&
		!wlr_seat_touch_has_grab(seat) && (seat->capabilities & WL_SEAT_CAPABILITY_POINTER) &&
		client && client->client == wl_resource_get_client(r->surface->resource) &&
		!wl_list_empty(&client->pointers) &&
		(!keyboard_device || (!keyboard_device->num_keycodes &&
			!wlr_keyboard_get_modifiers(keyboard_device)));
}

bool assist_review_click(const struct assist_authority *authority,
		const struct assist_review *review) {
	uint64_t now = now_ms();
	if (consuming || owner || !authority || !authority->revoked || !authority->consume ||
			!review || !review->session || !review->frame || review->proposal <= last_proposal ||
			review->expires_ms <= now || review->expires_ms - now > 10000 ||
			!server.wl_event_loop || !review->seat || !review->seat->wlr_seat ||
			!review->surface || !review->surface->resource || !ready(review) ||
			!assist_arm(&click, review->seat, assist_default_op(), review->surface,
				review->x, review->y, review->sx, review->sy)) {
		return false;
	}
	pending = *review;
	last_proposal = review->proposal;
	owner = authority;
	struct wlr_seat *seat = review->seat->wlr_seat;
	watch(owner->revoked, &revoked);
	watch(&seat->events.pointer_grab_begin, &pointer);
	watch(&seat->events.keyboard_grab_begin, &keyboard);
	watch(&seat->events.touch_grab_begin, &touch);
	watching_session = server.session != NULL;
	if (watching_session) {
		watch(&server.session->events.active, &active);
		watch(&server.session->events.destroy, &session_destroy);
	}
	click.cleanup = cleanup;
	timer = wl_event_loop_add_timer(server.wl_event_loop, expire, NULL);
	if (!timer || wl_event_source_timer_update(timer, (int)(review->expires_ms - now)) < 0) {
		assist_invalidate();
		return false;
	}
	return true;
}

static bool deliver(struct sway_seat *seat, struct wlr_surface *surface) {
	struct wlr_seat *wlr = seat->wlr_seat;
	if (wlr->pointer_state.focused_surface != surface) {
		return false;
	}
	uint32_t time = (uint32_t)now_ms();
	// No event loop turn, binding execution, cursor movement or focus changes.
	// Always pair the press, even when the Wayland serial wraps to zero.
	wlr_seat_pointer_send_button(wlr, time, BTN_LEFT, WL_POINTER_BUTTON_STATE_PRESSED);
	wlr_seat_pointer_send_frame(wlr);
	wlr_seat_pointer_send_button(wlr, time, BTN_LEFT, WL_POINTER_BUTTON_STATE_RELEASED);
	wlr_seat_pointer_send_frame(wlr);
	return true;
}

bool assist_approve_click(const struct assist_authority *authority, uint64_t proposal) {
	if (consuming || !owner || owner != authority || pending.proposal != proposal) {
		return false;
	}
	consuming = true;
	struct assist_review review = pending;
	bool approved = now_ms() < review.expires_ms && ready(&review) &&
		authority->consume(authority, &review);
	bool sent = approved && owner && now_ms() < review.expires_ms && ready(&review) &&
		assist_dispatch(&click, deliver);
	assist_invalidate();
	consuming = false;
	return sent;
}
