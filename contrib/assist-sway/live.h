#ifndef ASSIST_SWAY_LIVE_H
#define ASSIST_SWAY_LIVE_H

#include <stdbool.h>
#include <stdint.h>
#include <sys/types.h>

struct sway_seat;
struct wlr_surface;
struct wl_signal;

enum assist_action {
	ASSIST_CLICK = 0,
	ASSIST_SCROLL,
	ASSIST_KEY,
	ASSIST_TEXT = 3,
	ASSIST_DRAG = 4,
};

// Private to the compositor and its trusted portal backend. Never deserialize
// this structure from a client or use an ID as proof of approval.
struct assist_review {
	pid_t requester;
	uint64_t session, frame, proposal, epoch, expires_ms;
	struct sway_seat *seat;
	struct wlr_surface *surface;
	double x, y, sx, sy;
	enum assist_action action;
	// Only the selected payload may be nonzero. Positive steps scroll down.
	int32_t steps;
	uint32_t key; // Linux evdev code, not an XKB keycode or character.
	char text[33]; // One to 32 lowercase ASCII letters, digits or spaces, zero padded.
	int32_t dx, dy; // Relative surface pixels, at most 256 per axis.
};

struct assist_authority {
	struct wl_signal *revoked;
	bool (*consume)(const struct assist_authority *, const struct assist_review *);
};

uint64_t assist_epoch(void);
// Stop showing a prompt as soon as its review is revoked or expires.
bool assist_pending(const struct assist_authority *authority, uint64_t proposal);
void assist_invalidate(void);
bool assist_review_action(const struct assist_authority *authority,
		const struct assist_review *review);
bool assist_approve_action(const struct assist_authority *authority, uint64_t proposal);
// The original entry points never accept or approve non-click actions.
bool assist_review_click(const struct assist_authority *authority,
		const struct assist_review *review);
bool assist_approve_click(const struct assist_authority *authority, uint64_t proposal);

#endif
