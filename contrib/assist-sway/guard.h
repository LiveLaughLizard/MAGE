#ifndef ASSIST_SWAY_GUARD_H
#define ASSIST_SWAY_GUARD_H

#include <sway/input/cursor.h>

// One compositor-owned, zero-initialized object per proposed primary click.
// Its address must stay stable until dispatch or revocation.
struct assist_click {
	struct sway_seat *seat;
	struct wlr_surface *surface;
	const struct sway_seatop_impl *default_op;
	double x, y, sx, sy;
	struct wl_listener commit, unmap, destroy, keyboard, pointer, seat_destroy;
	void (*cleanup)(void);
};

bool assist_arm(struct assist_click *click, struct sway_seat *seat,
		const struct sway_seatop_impl *default_op, struct wlr_surface *surface,
		double x, double y, double sx, double sy);
void assist_revoke(struct assist_click *click);
bool assist_dispatch(struct assist_click *click,
		bool (*deliver)(struct sway_seat *, struct wlr_surface *));

#endif
