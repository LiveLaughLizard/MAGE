#include "guard.h"
#include <assert.h>
#include <stdio.h>
#include <wlr/types/wlr_cursor.h>

static struct wlr_surface target = {.mapped = true}, sibling = {.mapped = true};
static struct wlr_surface *hit = &target;
static struct sway_node node = {.type = N_CONTAINER};
static struct wlr_seat wlr;
static struct wlr_cursor position = {.x = 101, .y = 202};
static struct sway_cursor cursor = {.cursor = &position};
static const struct sway_seatop_impl normal;
static struct sway_seat seat = {
	.wlr_seat = &wlr, .cursor = &cursor, .has_focus = true, .seatop_impl = &normal,
};
static bool permitted = true;
static double local_x = 1;
static int calls;
static struct assist_click click;

bool seat_is_input_allowed(struct sway_seat *s, struct wlr_surface *surface) {
	assert(s == &seat && surface == &target);
	return permitted;
}

struct sway_node *node_at_coords(struct sway_seat *s, double x, double y,
		struct wlr_surface **surface, double *sx, double *sy) {
	assert(s == &seat && x == 101 && y == 202);
	*surface = hit;
	*sx = local_x;
	*sy = 2;
	return &node;
}

static bool record(struct sway_seat *s, struct wlr_surface *surface) {
	assert(s == &seat && surface == &target);
	assert(!click.seat);
	++calls;
	assert(!assist_dispatch(&click, record));
	return true;
}

static bool arm(void) {
	return assist_arm(&click, &seat, &normal, &target, 101, 202, 1, 2);
}

static void fresh(void) {
	assert(!click.seat);
	click = (struct assist_click){0};
	assert(arm());
}

int main(void) {
	struct wl_signal *signals[] = {
		&target.events.commit, &target.events.unmap, &target.events.destroy,
		&wlr.keyboard_state.events.focus_change, &wlr.pointer_state.events.focus_change,
		&wlr.events.destroy,
	};
	for (size_t i = 0; i < sizeof(signals) / sizeof(*signals); ++i) {
		wl_signal_init(signals[i]);
	}
	wl_list_init(&wlr.touch_state.touch_points);
	struct wlr_seat_pointer_grab pointer = {0};
	struct wlr_seat_keyboard_grab keyboard = {0};
	wlr.pointer_state.grab = wlr.pointer_state.default_grab = &pointer;
	wlr.keyboard_state.grab = wlr.keyboard_state.default_grab = &keyboard;
	wlr.keyboard_state.focused_surface = wlr.pointer_state.focused_surface = &target;
	wlr.pointer_state.sx = 1;
	wlr.pointer_state.sy = 2;

	hit = &sibling;
	assert(!arm());
	hit = &target;
	fresh();
	assert(!arm());
	assert(assist_dispatch(&click, record));
	assert(!arm() && !assist_dispatch(&click, record));
	fresh();
	assist_revoke(&click);
	assist_revoke(&click);
	assert(!assist_dispatch(&click, record));
	for (size_t i = 0; i < sizeof(signals) / sizeof(*signals); ++i) {
		fresh();
		wl_signal_emit_mutable(signals[i], NULL);
		// Even an identical final state must not revive the proposal.
		assert(!assist_dispatch(&click, record));
		for (size_t j = 0; j < sizeof(signals) / sizeof(*signals); ++j) {
			assert(wl_list_empty(&signals[j]->listener_list));
		}
	}

#define REJECT(field, changed, restored) do { \
	fresh(); \
	field = changed; \
	assert(!assist_dispatch(&click, record)); \
	field = restored; \
	assert(!assist_dispatch(&click, record)); \
} while (0)
	REJECT(hit, &sibling, &target);
	REJECT(hit, NULL, &target);
	REJECT(wlr.keyboard_state.focused_surface, &sibling, &target);
	REJECT(wlr.pointer_state.focused_surface, &sibling, &target);
	REJECT(node.type, N_WORKSPACE, N_CONTAINER);
	REJECT(node.destroying, true, false);
	REJECT(target.mapped, false, true);
	REJECT(position.x, 102, 101);
	REJECT(local_x, 3, 1);
	REJECT(wlr.pointer_state.sy, 3, 2);
	REJECT(wlr.pointer_state.button_count, 1, 0);
	REJECT(permitted, false, true);
	REJECT(seat.seatop_impl, NULL, &normal);
	struct wlr_seat_pointer_grab grab = {0};
	REJECT(wlr.pointer_state.grab, &grab, &pointer);
	assert(calls == 1);
	puts("Sway conditional click guard tests passed (recording sink only).");
}
