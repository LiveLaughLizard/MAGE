// A compositor-local, single-action portal. No XDG RemoteDesktop grant or
// Wayland client message can authorize input.
#define _GNU_SOURCE
#include "bridge.h"
#include "confirm.h"
#include <fcntl.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>
#include <wlr/types/wlr_cursor.h>
#include "sway/input/cursor.h"
#include "sway/input/input-manager.h"
#include "sway/server.h"

static int listener = -1, executable = -1, peer = -1, process = -1;
static struct wl_event_source *accept_source, *input, *timer;
static struct sockaddr_un address = {.sun_family = AF_UNIX};
static struct wl_signal revoked;
static struct assist_review review;
static uint64_t sequence;
static bool reviewing, approving;

static uint64_t milliseconds(void) {
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static bool authenticated(void) {
	struct pollfd alive = {.fd = process, .events = POLLIN};
	struct stat pinned, current;
	char path[64];
	snprintf(path, sizeof(path), "/proc/%d/exe", review.requester);
	return process >= 0 && !fstat(executable, &pinned) && !stat(path, &current) &&
		pinned.st_dev == current.st_dev && pinned.st_ino == current.st_ino &&
		poll(&alive, 1, 0) == 0;
}

static bool consume(const struct assist_authority *, const struct assist_review *);
static const struct assist_authority authority = {&revoked, consume};

static bool consume(const struct assist_authority *owner, const struct assist_review *r) {
	if (!approving || owner != &authority || review.proposal != r->proposal ||
			review.session != r->session || review.frame != r->frame ||
			review.requester != r->requester || review.epoch != assist_epoch()) {
		return false;
	}
	approving = false;
	return authenticated();
}

void assist_answer(bool approved) {
	if (peer < 0) {
		return;
	}
	if (reviewing) {
		reviewing = false;
		approving = approved && assist_pending(&authority, review.proposal);
		assist_decide(peer, &authority, review.proposal, approving);
		approving = false;
		assist_confirm_end();
	} else {
		send(peer, "\0", 1, MSG_DONTWAIT | MSG_NOSIGNAL);
	}
	if (timer) {
		wl_event_source_remove(timer);
		timer = NULL;
	}
	if (input) {
		wl_event_source_remove(input);
		input = NULL;
	}
	close(peer);
	if (process >= 0) {
		close(process);
	}
	peer = process = -1;
	review = (struct assist_review){0};
}

static int tick(void *data) {
	if (!reviewing || !assist_pending(&authority, review.proposal) ||
			!authenticated() || wl_event_source_timer_update(timer, 20) < 0) {
		assist_answer(false);
	}
	return 0;
}

static int receive_action(int fd, uint32_t mask, void *data) {
	if (reviewing || mask != WL_EVENT_READABLE || !authenticated() ||
			review.epoch != assist_epoch() || milliseconds() >= review.expires_ms ||
			!assist_peek_action(fd, &review)) {
		assist_answer(false);
		return 0;
	}
	// Resolve the target here, not from client coordinates. The only review
	// that authorizes delivery starts after this snapshot has been armed.
	struct sway_seat *seat = input_manager_get_default_seat();
	if (seat && seat->wlr_seat && seat->cursor && seat->cursor->cursor) {
		review.seat = seat;
		review.surface = seat->wlr_seat->pointer_state.focused_surface;
		review.sx = seat->wlr_seat->pointer_state.sx;
		review.sy = seat->wlr_seat->pointer_state.sy;
		review.x = seat->cursor->cursor->x;
		review.y = seat->cursor->cursor->y;
		review.expires_ms = milliseconds() + 10000;
		reviewing = assist_propose(fd, &authority, &review);
	}
	if (!reviewing || wl_event_source_timer_update(timer, 20) < 0 ||
			!assist_confirm_start(&review)) {
		assist_answer(false);
	}
	return 0;
}

static int accept_client(int fd, uint32_t mask, void *data) {
	int client = accept4(fd, NULL, NULL, SOCK_CLOEXEC | SOCK_NONBLOCK);
	if (client < 0) {
		return 0;
	}
	if (peer >= 0 || sequence == UINT64_MAX) {
		close(client);
		return 0;
	}
	peer = client;
	struct ucred cred;
	socklen_t size = sizeof(cred);
	if (getsockopt(peer, SOL_SOCKET, SO_PEERCRED, &cred, &size) ||
			cred.uid != geteuid() || cred.pid <= 0) {
		assist_answer(false);
		return 0;
	}
	review.requester = cred.pid;
	size = sizeof(process);
	if (getsockopt(peer, SOL_SOCKET, SO_PEERPIDFD, &process, &size) || !authenticated()) {
		assist_answer(false);
		return 0;
	}
	review.session = ++sequence;
	review.frame = review.epoch = assist_epoch();
	review.proposal = sequence;
	review.expires_ms = milliseconds() + 1000;
	uint64_t ids[] = {htobe64(review.session), htobe64(review.frame), htobe64(review.proposal)};
	input = wl_event_loop_add_fd(server.wl_event_loop, peer, WL_EVENT_READABLE,
		receive_action, NULL);
	timer = wl_event_loop_add_timer(server.wl_event_loop, tick, NULL);
	if (!input || !timer || wl_event_source_timer_update(timer, 1000) < 0 ||
			send(peer, ids, sizeof(ids), MSG_NOSIGNAL) != sizeof(ids)) {
		assist_answer(false);
	}
	return 0;
}

void assist_portal_stop(void) {
	assist_answer(false);
	if (accept_source) {
		wl_event_source_remove(accept_source);
		accept_source = NULL;
	}
	if (listener >= 0) {
		close(listener);
		listener = -1;
	}
	if (executable >= 0) {
		close(executable);
		executable = -1;
	}
	if (address.sun_path[0]) {
		unlink(address.sun_path);
		address.sun_path[0] = '\0';
	}
}

void assist_portal_start(void) {
	const char *path = getenv("MAGE_SWAY_CLIENT");
	const char *dir = getenv("XDG_RUNTIME_DIR");
	struct stat status;
	if (!path || *path != '/' || !dir || *dir != '/' || stat(dir, &status) ||
			!S_ISDIR(status.st_mode) || status.st_uid != geteuid() ||
			(status.st_mode & 077) || !server.socket || strchr(server.socket, '/')) {
		return;
	}
	wl_signal_init(&revoked);
	executable = open(path, O_PATH | O_CLOEXEC);
	listener = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
	int n = snprintf(address.sun_path, sizeof(address.sun_path), "%s/%s.mage", dir, server.socket);
	if (executable < 0 || listener < 0 || n < 0 || (size_t)n >= sizeof(address.sun_path) ||
			bind(listener, (struct sockaddr *)&address, sizeof(address))) {
		address.sun_path[0] = '\0';
		assist_portal_stop();
		return;
	}
	if (listen(listener, 1) || !(accept_source = wl_event_loop_add_fd(server.wl_event_loop,
			listener, WL_EVENT_READABLE, accept_client, NULL))) {
		assist_portal_stop();
	}
}
