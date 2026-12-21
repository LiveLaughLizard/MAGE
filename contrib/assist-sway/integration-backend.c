// Linked only into the disposable headless test build. The test owns the
// seat, output, approval callback and only mapped window.
#include "live.h"
#include "bridge.h"
#include "confirm.h"
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>
#include <assert.h>
#include <linux/input-event-codes.h>
#include <stdio.h>
#include <time.h>
#include <wlr/backend/headless.h>
#include <wlr/backend/multi.h>
#include <wlr/interfaces/wlr_pointer.h>
#include <wlr/interfaces/wlr_keyboard.h>
#include <wlr/types/wlr_cursor.h>
#include <wlr/types/wlr_compositor.h>
#include "sway/input/cursor.h"
#include "sway/input/input-manager.h"
#include "sway/server.h"
#include "util.h"

#ifdef NDEBUG
#error The test backend requires assertions.
#endif

static struct wl_event_source *timer;
static struct wlr_pointer *pointer;

bool fixture_reveal(const struct assist_review *);

// This symbol is linked only in the disposable, headless test build.
bool fixture_confirm(const struct assist_review *r) {
	assert(!server.session && !assist_confirm_start(r));
	assert(r->action == ASSIST_CLICK && r->requester > 0);
	if (r->proposal == 1) {
		fprintf(stderr, "Physical confirmation unavailable. Refused.\n");
		return false;
	}
	assert(r->proposal == 2 || r->proposal == 3);
	return fixture_reveal(r);
}
static unsigned int consumed;

static bool consume(const struct assist_authority *authority,
		const struct assist_review *review) {
	assert((!consumed && review->proposal == 3 && review->action == ASSIST_CLICK) ||
		(consumed == 1 && review->proposal == 4 && review->action == ASSIST_SCROLL &&
			review->steps == -10) ||
		(consumed == 2 && review->proposal == 7 && review->action == ASSIST_KEY &&
			review->key == KEY_A) ||
		(consumed == 3 && review->proposal == 12 && review->action == ASSIST_TEXT &&
			!strcmp(review->text, "az 09")) ||
		(consumed == 4 && review->proposal == 14 && review->action == ASSIST_DRAG &&
			review->dx == 24 && review->dy == -12));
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
	if (getenv("MAGE_TEST_PORTAL")) {
		wl_event_source_remove(timer);
		return 0;
	}
	assert(assist_review_click(&authority, &review));
	assert(assist_pending(&authority, 1) && !assist_pending(&authority, 2));
	// Even unchanged coordinates must invalidate review through Sway's activity hook.
	move();
	assert(!assist_pending(&authority, 1));
	assert(review.epoch != assist_epoch());
	assert(!assist_approve_click(&authority, 1) && !consumed);
	review.epoch = assist_epoch();
	review.frame = review.proposal = 2;
	assert(assist_review_click(&authority, &review));
	wl_signal_emit_mutable(&revoked, NULL);
	assert(!assist_approve_click(&authority, 2) && !consumed);
	review.epoch = assist_epoch();
	review.frame = review.proposal = 3;
	int pair[2];
	assert(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, pair) == 0);
	unsigned char request[34] = { 'M', 'A', 'G', '1', [11]=1, [19]=3, [27]=3 };
	const char *peer = getenv("MAGE_TEST_BRIDGE");
	pid_t pid = -1;
	if (peer && *peer) {
		pid = fork();
		assert(pid >= 0);
		if (!pid) {
			close(pair[0]);
			assert(dup2(pair[1], STDIN_FILENO) == STDIN_FILENO);
			close(pair[1]);
			execl(peer, peer, (char *)NULL);
			_exit(1);
		}
		close(pair[1]);
		char ready;
		assert(recv(pair[0], &ready, 1, MSG_PEEK) == 1);
	} else {
		assert(send(pair[1], request, 33, 0) == 33);
	}
	assert(assist_propose(pair[0], &authority, &review) && !consumed);
	assert(assist_decide(pair[0], &authority, 3, true) && consumed == 1);
	assert(!assist_decide(pair[0], &authority, 3, true));
	if (pid > 0) {
		// Sway ignores SIGCHLD. Require acknowledgment from the test peer.
		char ack;
		assert(recv(pair[0], &ack, 1, 0) == 1 && ack == 'Y');
	} else {
		unsigned char reply;
		assert(recv(pair[1], &reply, 1, 0) == 1 && reply == 1);
		close(pair[1]);
	}
	close(pair[0]);
	assert(!assist_approve_click(&authority, 3));
	review.epoch = assist_epoch();
	review.frame = review.proposal = 4;
	review.action = ASSIST_SCROLL;
	assert(!assist_review_action(&authority, &review));
	review.steps = -11;
	assert(!assist_review_action(&authority, &review));
	review.steps = 11;
	assert(!assist_review_action(&authority, &review));
	review.steps = -10;
	assert(!assist_review_click(&authority, &review));
	assert(assist_review_action(&authority, &review));
	assert(!assist_approve_click(&authority, 4));
	review.steps = 10;
	assert(assist_approve_action(&authority, 4));
	assert(!assist_approve_action(&authority, 4));
	review.epoch = assist_epoch();
	review.frame = review.proposal = 5;
	assert(assist_review_action(&authority, &review));
	wl_signal_emit_mutable(&revoked, NULL);
	assert(!assist_approve_action(&authority, 5));
	review.epoch = assist_epoch();
	review.frame = review.proposal = 6;
	review.action = ASSIST_KEY;
	review.key = KEY_A;
	assert(!assist_review_action(&authority, &review));
	review.steps = 0;
	review.key = KEY_LEFTSHIFT;
	assert(!assist_review_action(&authority, &review));
	review.key = KEY_ENTER;
	assert(!assist_review_action(&authority, &review));
	review.key = KEY_A;
	assert(assist_review_action(&authority, &review));
	struct wlr_keyboard *keyboard = wlr_seat_get_keyboard(seat->wlr_seat);
	keyboard->num_keycodes = 1;
	assert(!assist_approve_action(&authority, 6));
	keyboard->num_keycodes = 0;
	assert(!assist_approve_action(&authority, 6));
	review.epoch = assist_epoch();
	review.frame = review.proposal = 7;
	assert(assist_review_action(&authority, &review));
	review.key = KEY_B;
	assert(assist_approve_action(&authority, 7) && consumed == 3);
	assert(!assist_approve_action(&authority, 7));
	review.action = ASSIST_CLICK;
	review.key = 0;
	for (int i = 8; i <= 10; ++i) {
		assert(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, pair) == 0);
		review.frame = review.proposal = i;
		review.epoch = assist_epoch();
		request[19] = request[27] = i;
		assert(send(pair[1], request, 34, 0) == 34);
		assert(!assist_propose(pair[0], &authority, &review));
		request[19]--;
		assert(send(pair[1], request, 33, 0) == 33);
		assert(!assist_propose(pair[0], &authority, &review));
		request[19]++;
		assert(send(pair[1], request, 33, 0) == 33);
		assert(assist_propose(pair[0], &authority, &review));
		if (i == 8) {
			close(pair[1]);
		} else if (i == 9) {
			assert(send(pair[1], request, 33, 0) == 33);
		}
		assert(!assist_decide(pair[0], &authority, i, i != 10) && consumed == 3);
		assert(!assist_approve_action(&authority, i));
		if (i != 8) {
			close(pair[1]);
		}
		close(pair[0]);
	}
	review.frame = review.proposal = 11;
	review.epoch = assist_epoch();
	review.action = ASSIST_TEXT;
	assert(!assist_review_action(&authority, &review));
	memset(review.text, 'a', sizeof(review.text));
	assert(!assist_review_action(&authority, &review));
	memset(review.text, 0, sizeof(review.text));
	strcpy(review.text, "az 09");
	review.text[32] = 'a';
	assert(!assist_review_action(&authority, &review));
	review.text[32] = 0;
	review.text[1] = 'Z';
	assert(!assist_review_action(&authority, &review));
	review.text[1] = 'z';
	review.dx = 1;
	assert(!assist_review_action(&authority, &review));
	review.dx = 0;
	assert(assist_review_action(&authority, &review));
	xkb_state_update_key(keyboard->xkb_state, KEY_LEFTSHIFT + 8, XKB_KEY_DOWN);
	assert(!assist_approve_action(&authority, 11) && consumed == 3);
	xkb_state_update_key(keyboard->xkb_state, KEY_LEFTSHIFT + 8, XKB_KEY_UP);
	review.frame = review.proposal = 12;
	review.epoch = assist_epoch();
	unsigned char extended[69] = {'M', 'A', 'G', '2', [11]=1, [19]=12, [27]=12, [28]=3};
	memcpy(extended + 37, review.text, 32);
	assert(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, pair) == 0);
	extended[37] = 'b';
	assert(send(pair[1], extended, 69, 0) == 69);
	assert(!assist_propose(pair[0], &authority, &review));
	extended[37] = 'a';
	assert(send(pair[1], extended, 69, 0) == 69);
	assert(assist_propose(pair[0], &authority, &review));
	assert(assist_decide(pair[0], &authority, 12, true) && consumed == 4);
	unsigned char ack;
	assert(recv(pair[1], &ack, 1, 0) == 1 && ack == 1);
	review.frame = review.proposal = 13;
	review.epoch = assist_epoch();
	review.action = ASSIST_DRAG;
	review.dx = 24;
	review.dy = -12;
	assert(!assist_review_action(&authority, &review));
	memset(review.text, 0, sizeof(review.text));
	review.dx = INT32_MIN;
	assert(!assist_review_action(&authority, &review));
	review.dx = 24;
	assert(assist_review_action(&authority, &review));
	// Leave both endpoints unchanged but remove an intermediate input pixel.
	pixman_region32_t hole;
	pixman_region32_init_rect(&hole, review.sx + 12, review.sy - 6, 1, 1);
	assert(pixman_region32_subtract(&surface->input_region, &surface->input_region, &hole));
	assert(!assist_approve_action(&authority, 13) && consumed == 4);
	assert(pixman_region32_union(&surface->input_region, &surface->input_region, &hole));
	pixman_region32_fini(&hole);
	review.frame = review.proposal = 14;
	review.epoch = assist_epoch();
	extended[19] = extended[27] = 14;
	extended[28] = 4;
	extended[32] = 24;
	memset(extended + 33, 0xff, 3);
	extended[36] = 0xf4;
	memset(extended + 37, 0, 32);
	assert(send(pair[1], extended, 69, 0) == 69);
	assert(assist_propose(pair[0], &authority, &review));
	assert(assist_decide(pair[0], &authority, 14, true) && consumed == 5);
	assert(recv(pair[1], &ack, 1, 0) == 1 && ack == 1);
	close(pair[0]);
	close(pair[1]);
	assert(seat->cursor->cursor->x == review.x && seat->cursor->cursor->y == review.y);
	fprintf(stderr, "Activity, revocation, replay, changed key state and path blocked. Fresh approval consumed once.\n");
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
	static const struct wlr_keyboard_impl keyboard_impl = { .name = "test" };
	static struct wlr_keyboard keyboard;
	wlr_keyboard_init(&keyboard, &keyboard_impl, "test");
	wl_signal_emit_mutable(&server.backend->events.new_input, &keyboard.base);
	timer = wl_event_loop_add_timer(server.wl_event_loop, exercise, NULL);
	assert(timer && wl_event_source_timer_update(timer, 20) == 0);
}
