#define _POSIX_C_SOURCE 200809L
#include "live.h"
#include "guard.h"
#include <linux/input-event-codes.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <wlr/backend/session.h>
#include <wlr/types/wlr_keyboard.h>
#include <wlr/types/wlr_pointer.h>
#include <sway/server.h>

// Defined beside Sway's private seatop_impl, not supplied by the caller.
const struct sway_seatop_impl *assist_default_op(void);

static uint64_t epoch = 1, last_proposal;
static struct assist_click click;
static struct assist_review pending;
static uint32_t text_keys[sizeof(pending.text)];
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
	// Dispatch disarms before calling deliver. Keep its reviewed payload
	// until the synchronous approval finishes, with re-entry blocked.
	if (!consuming) {
		pending = (struct assist_review){0};
	}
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

bool assist_pending(const struct assist_authority *authority, uint64_t proposal) {
	return !consuming && owner && owner == authority && pending.proposal == proposal &&
		now_ms() < pending.expires_ms;
}

static bool plain_key(struct wlr_keyboard *device, uint32_t key) {
	if (!device || !device->xkb_state || !device->keymap ||
			xkb_state_get_keymap(device->xkb_state) != device->keymap ||
			!((key >= KEY_1 && key <= KEY_0) || (key >= KEY_Q && key <= KEY_P) ||
			(key >= KEY_A && key <= KEY_L) || (key >= KEY_Z && key <= KEY_M) ||
			key == KEY_SPACE)) {
		return false;
	}
	// A custom layout can turn even a letter key into a modifier. Inspect
	// the active symbol and simulate the pair without touching the seat.
	xkb_keycode_t code = key + 8;
	xkb_keysym_t sym = xkb_state_key_get_one_sym(device->xkb_state, code);
	if (!((sym >= XKB_KEY_a && sym <= XKB_KEY_z) ||
			(sym >= XKB_KEY_0 && sym <= XKB_KEY_9) || sym == XKB_KEY_space)) {
		return false;
	}
	struct xkb_state *state = xkb_state_new(device->keymap);
	if (!state) {
		return false;
	}
	xkb_state_update_mask(state, 0, 0, 0, 0, 0, device->modifiers.group);
	bool plain = xkb_state_key_get_one_sym(state, code) == sym &&
		!xkb_state_update_key(state, code, XKB_KEY_DOWN) &&
		!xkb_state_update_key(state, code, XKB_KEY_UP);
	xkb_state_unref(state);
	return plain;
}

static bool zero_tail(const struct assist_review *r, size_t start) {
	for (size_t i = start; i < sizeof(r->text); ++i) {
		if (r->text[i]) {
			return false;
		}
	}
	return true;
}

// Resolve the entire sequence before sending anything. Check the same
// physical keys against the active layout on both sides of consumption.
static bool plain_text(struct wlr_keyboard *device, const struct assist_review *r) {
	if (!device || !device->xkb_state || !r->text[0] || r->text[sizeof(r->text) - 1]) {
		return false;
	}
	size_t i = 0;
	for (; r->text[i]; ++i) {
		unsigned char ch = r->text[i];
		if (!((ch >= 'a' && ch <= 'z') || (ch >= '0' && ch <= '9') || ch == ' ')) {
			return false;
		}
		uint32_t key = KEY_1;
		for (; key <= KEY_SPACE; ++key) {
			if (xkb_state_key_get_one_sym(device->xkb_state, key + 8) == ch &&
					plain_key(device, key)) {
				break;
			}
		}
		if (key > KEY_SPACE || (consuming && key != text_keys[i])) {
			return false;
		}
		text_keys[i] = key;
	}
	return zero_tail(r, i);
}

static bool drag_point(const struct assist_review *r, double dx, double dy) {
	struct wlr_surface *hit = NULL;
	double sx, sy;
	struct sway_node *node = node_at_coords(r->seat, r->x + dx, r->y + dy, &hit, &sx, &sy);
	return node && node->type == N_CONTAINER && !node->destroying && hit == r->surface &&
		sx == r->sx + dx && sy == r->sy + dy;
}

static int drag_steps(const struct assist_review *r) {
	return abs(r->dx) > abs(r->dy) ? abs(r->dx) : abs(r->dy);
}

// Hit-test exactly the 24.8 coordinates received by the client.
static double drag_offset(double origin, int delta, int i, int steps) {
	double position = origin + (double)delta * i / steps;
	return wl_fixed_to_double(wl_fixed_from_double(position)) - origin;
}

static bool valid_drag(const struct assist_review *r) {
	// Leave headroom for the whole path within Wayland's signed 24.8 range.
	const double limit = (1 << 23) - 257;
	if (r->dx < -256 || r->dx > 256 || r->dy < -256 || r->dy > 256 ||
			(!r->dx && !r->dy) || !(r->x >= -limit && r->x <= limit &&
			r->y >= -limit && r->y <= limit && r->sx >= 0 && r->sx <= limit &&
			r->sy >= 0 && r->sy <= limit && r->sx + r->dx >= 0 && r->sy + r->dy >= 0)) {
		return false;
	}
	// Each segment spans at most one pixel per axis. Check the other two
	// corners too, so a diagonal cannot skip a pixel of another input region.
	int steps = drag_steps(r);
	double x = drag_offset(r->sx, 0, 0, steps);
	double y = drag_offset(r->sy, 0, 0, steps);
	if (!drag_point(r, x, y)) {
		return false;
	}
	for (int i = 1; i <= steps; ++i) {
		double dx = drag_offset(r->sx, r->dx, i, steps);
		double dy = drag_offset(r->sy, r->dy, i, steps);
		if (!drag_point(r, dx, dy) || (r->dx && r->dy &&
				(!drag_point(r, x, dy) || !drag_point(r, dx, y)))) {
			return false;
		}
		x = dx;
		y = dy;
	}
	return true;
}

static bool valid_action(const struct assist_review *r, struct wlr_seat_client *client,
		struct wlr_keyboard *device) {
	struct wlr_seat *seat = r->seat->wlr_seat;
	if ((r->action != ASSIST_TEXT && !zero_tail(r, 0)) ||
			(r->action != ASSIST_DRAG && (r->dx || r->dy))) {
		return false;
	}
	switch (r->action) {
	case ASSIST_CLICK:
		return !r->steps && !r->key;
	case ASSIST_SCROLL:
		return !r->key && r->steps && r->steps >= -10 && r->steps <= 10;
	case ASSIST_KEY:
	case ASSIST_TEXT:
		return !r->steps && (seat->capabilities & WL_SEAT_CAPABILITY_KEYBOARD) &&
			seat->keyboard_state.focused_client == client &&
			!wl_list_empty(&client->keyboards) && (r->action == ASSIST_KEY ?
				plain_key(device, r->key) : !r->key && plain_text(device, r));
	case ASSIST_DRAG:
		return !r->key && !r->steps && valid_drag(r);
	}
	return false;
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
			!wlr_keyboard_get_modifiers(keyboard_device))) &&
		valid_action(r, client, keyboard_device);
}

bool assist_review_action(const struct assist_authority *authority,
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
	if (pending.action == ASSIST_SCROLL) {
		wlr_seat_pointer_send_axis(wlr, time, WL_POINTER_AXIS_VERTICAL_SCROLL,
			15.0 * pending.steps, WLR_POINTER_AXIS_DISCRETE_STEP * pending.steps,
			WL_POINTER_AXIS_SOURCE_WHEEL, WL_POINTER_AXIS_RELATIVE_DIRECTION_IDENTICAL);
		wlr_seat_pointer_send_frame(wlr);
		return true;
	}
	if (pending.action == ASSIST_KEY || pending.action == ASSIST_TEXT) {
		if (wlr->keyboard_state.focused_surface != surface) {
			return false;
		}
		size_t count = pending.action == ASSIST_KEY ? 1 : strlen(pending.text);
		for (size_t i = 0; i < count; ++i) {
			uint32_t key = pending.action == ASSIST_KEY ? pending.key : text_keys[i];
			wlr_seat_keyboard_send_key(wlr, time, key, WL_KEYBOARD_KEY_STATE_PRESSED);
			wlr_seat_keyboard_send_key(wlr, time, key, WL_KEYBOARD_KEY_STATE_RELEASED);
		}
		return true;
	}
	if (pending.action != ASSIST_CLICK && pending.action != ASSIST_DRAG) {
		return false;
	}
	wlr_seat_pointer_send_button(wlr, time, BTN_LEFT, WL_POINTER_BUTTON_STATE_PRESSED);
	wlr_seat_pointer_send_frame(wlr);
	if (pending.action == ASSIST_DRAG) {
		int steps = drag_steps(&pending);
		for (int i = 1; i <= steps; ++i) {
			wlr_seat_pointer_send_motion(wlr, time,
				pending.sx + drag_offset(pending.sx, pending.dx, i, steps),
				pending.sy + drag_offset(pending.sy, pending.dy, i, steps));
			wlr_seat_pointer_send_frame(wlr);
		}
	}
	wlr_seat_pointer_send_button(wlr, time, BTN_LEFT, WL_POINTER_BUTTON_STATE_RELEASED);
	wlr_seat_pointer_send_frame(wlr);
	if (pending.action == ASSIST_DRAG) {
		wlr_seat_pointer_send_motion(wlr, time, pending.sx, pending.sy);
		wlr_seat_pointer_send_frame(wlr);
	}
	return true;
}

bool assist_approve_action(const struct assist_authority *authority, uint64_t proposal) {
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
	pending = (struct assist_review){0};
	consuming = false;
	return sent;
}

bool assist_review_click(const struct assist_authority *authority,
		const struct assist_review *review) {
	return review && review->action == ASSIST_CLICK && assist_review_action(authority, review);
}

bool assist_approve_click(const struct assist_authority *authority, uint64_t proposal) {
	return pending.action == ASSIST_CLICK && assist_approve_action(authority, proposal);
}
