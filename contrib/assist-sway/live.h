#ifndef ASSIST_SWAY_LIVE_H
#define ASSIST_SWAY_LIVE_H

#include <stdbool.h>
#include <stdint.h>

struct sway_seat;
struct wlr_surface;
struct wl_signal;

// Private to the compositor and its trusted portal backend. Never deserialize
// this structure from a client or use an ID as proof of approval.
struct assist_review {
	uint64_t session, frame, proposal, epoch, expires_ms;
	struct sway_seat *seat;
	struct wlr_surface *surface;
	double x, y, sx, sy;
};

struct assist_authority {
	struct wl_signal *revoked;
	bool (*consume)(const struct assist_authority *, const struct assist_review *);
};

uint64_t assist_epoch(void);
void assist_invalidate(void);
bool assist_review_click(const struct assist_authority *authority,
		const struct assist_review *review);
bool assist_approve_click(const struct assist_authority *authority, uint64_t proposal);

#endif
