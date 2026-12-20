#include "guard.h"
#include <math.h>
#include <wlr/types/wlr_cursor.h>

void assist_revoke(struct assist_click *click) {
	if (!click->seat) {
		return;
	}
	wl_list_remove(&click->commit.link);
	wl_list_remove(&click->unmap.link);
	wl_list_remove(&click->destroy.link);
	wl_list_remove(&click->keyboard.link);
	wl_list_remove(&click->pointer.link);
	wl_list_remove(&click->seat_destroy.link);
	click->seat = NULL;
	click->surface = NULL;
	if (click->cleanup) {
		click->cleanup();
	}
}

#define INVALIDATE(field) \
	static void invalidate_##field(struct wl_listener *listener, void *data) { \
		(void)data; \
		struct assist_click *click = wl_container_of(listener, click, field); \
		assist_revoke(click); \
	}
INVALIDATE(commit)
INVALIDATE(unmap)
INVALIDATE(destroy)
INVALIDATE(keyboard)
INVALIDATE(pointer)
INVALIDATE(seat_destroy)

static bool matches(const struct assist_click *click) {
	struct sway_seat *seat = click->seat;
	struct wlr_surface *surface = click->surface;
	struct wlr_seat *wlr = seat->wlr_seat;
	struct sway_cursor *cursor = seat->cursor;
	if (!wlr || !cursor || !cursor->cursor || cursor->hidden ||
			cursor->pressed_button_count || cursor->active_constraint ||
			!seat->has_focus || seat->focused_layer ||
			seat->seatop_impl != click->default_op || !surface->mapped ||
			!seat_is_input_allowed(seat, surface) ||
			wlr->drag || !wl_list_empty(&wlr->touch_state.touch_points) ||
			wlr->pointer_state.button_count ||
			!wlr->pointer_state.default_grab || !wlr->keyboard_state.default_grab ||
			wlr->pointer_state.grab != wlr->pointer_state.default_grab ||
			wlr->keyboard_state.grab != wlr->keyboard_state.default_grab ||
			wlr->keyboard_state.focused_surface != surface ||
			wlr->pointer_state.focused_surface != surface ||
			cursor->cursor->x != click->x || cursor->cursor->y != click->y ||
			wlr->pointer_state.sx != click->sx || wlr->pointer_state.sy != click->sy) {
		return false;
	}
	struct wlr_surface *hit = NULL;
	double sx = NAN, sy = NAN;
	struct sway_node *node = node_at_coords(seat, click->x, click->y, &hit, &sx, &sy);
	return node && node->type == N_CONTAINER && !node->destroying &&
		hit == surface && sx == click->sx && sy == click->sy;
}

bool assist_arm(struct assist_click *click, struct sway_seat *seat,
		const struct sway_seatop_impl *default_op, struct wlr_surface *surface,
		double x, double y, double sx, double sy) {
	if (click->default_op || !seat || !default_op || !surface ||
			!isfinite(x) || !isfinite(y) || !isfinite(sx) || !isfinite(sy)) {
		return false;
	}
	*click = (struct assist_click){
		.seat = seat, .surface = surface, .default_op = default_op,
		.x = x, .y = y, .sx = sx, .sy = sy,
	};
	if (!matches(click)) {
		*click = (struct assist_click){0};
		return false;
	}
	struct wlr_seat *wlr = seat->wlr_seat;
#define WATCH(field, signal) \
	click->field.notify = invalidate_##field; \
	wl_signal_add(&(signal), &click->field)
	WATCH(commit, surface->events.commit);
	WATCH(unmap, surface->events.unmap);
	WATCH(destroy, surface->events.destroy);
	WATCH(keyboard, wlr->keyboard_state.events.focus_change);
	WATCH(pointer, wlr->pointer_state.events.focus_change);
	WATCH(seat_destroy, wlr->events.destroy);
	return true;
}

bool assist_dispatch(struct assist_click *click,
		bool (*deliver)(struct sway_seat *, struct wlr_surface *)) {
	if (!click->seat) {
		return false;
	}
	struct sway_seat *seat = click->seat;
	struct wlr_surface *surface = click->surface;
	bool allowed = deliver && matches(click);
	// Consume even on rejection. Never return a permit for later use.
	assist_revoke(click);
	return allowed && deliver(seat, surface);
}
