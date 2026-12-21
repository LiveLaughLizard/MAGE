#include "bridge.h"
#include <errno.h>
#include <string.h>
#include <sys/socket.h>

static const struct assist_authority *owner;
static uint64_t id, epoch;
static int channel = -1;

static uint64_t read_be(const unsigned char *bytes, size_t count) {
	uint64_t value = 0;
	for (size_t i = 0; i < count; ++i) {
		value = value << 8 | bytes[i];
	}
	return value;
}

// EOF, an extra message (including cancellation), or an error fails closed.
static bool quiet(int fd) {
	unsigned char byte;
	return recv(fd, &byte, 1, MSG_DONTWAIT | MSG_PEEK) < 0 && errno == EAGAIN;
}

bool assist_peek_action(int fd, struct assist_review *review) {
	unsigned char bytes[69];
	ssize_t n = recv(fd, bytes, sizeof(bytes), MSG_DONTWAIT | MSG_PEEK | MSG_TRUNC);
	if (n == 33 && !memcmp(bytes, "MAG1", 4) && bytes[28] <= ASSIST_KEY) {
		review->action = bytes[28];
		if (review->action == ASSIST_KEY) {
			review->key = read_be(bytes + 29, 4);
		} else {
			review->steps = (int32_t)read_be(bytes + 29, 4);
		}
		return true;
	}
	if (n == 69 && !memcmp(bytes, "MAG2", 4) &&
			(bytes[28] == ASSIST_TEXT || bytes[28] == ASSIST_DRAG)) {
		review->action = bytes[28];
		review->dx = (int32_t)read_be(bytes + 29, 4);
		review->dy = (int32_t)read_be(bytes + 33, 4);
		memcpy(review->text, bytes + 37, 32);
		review->text[32] = '\0';
		return true;
	}
	return false;
}

bool assist_propose(int fd, const struct assist_authority *authority,
		const struct assist_review *expected) {
	int type;
	socklen_t size = sizeof(type);
	unsigned char bytes[69];
	bool extended = expected &&
		(expected->action == ASSIST_TEXT || expected->action == ASSIST_DRAG);
	if (owner || !expected || !authority ||
			getsockopt(fd, SOL_SOCKET, SO_TYPE, &type, &size) ||
			type != SOCK_SEQPACKET ||
			recv(fd, bytes, sizeof(bytes), MSG_DONTWAIT | MSG_TRUNC) != (extended ? 69 : 33) ||
			memcmp(bytes, extended ? "MAG2" : "MAG1", 4) ||
			read_be(bytes + 4, 8) != expected->session ||
			read_be(bytes + 12, 8) != expected->frame ||
			read_be(bytes + 20, 8) != expected->proposal ||
			bytes[28] != expected->action ||
			(extended ? (read_be(bytes + 29, 4) != (uint32_t)expected->dx ||
				read_be(bytes + 33, 4) != (uint32_t)expected->dy ||
				memcmp(bytes + 37, expected->text, 32)) :
				read_be(bytes + 29, 4) != (expected->action == ASSIST_KEY ?
					expected->key : (uint32_t)expected->steps)) ||
			!quiet(fd) || !assist_review_action(authority, expected)) {
		return false;
	}
	owner = authority;
	id = expected->proposal;
	epoch = expected->epoch;
	channel = fd;
	return true;
}

bool assist_decide(int fd, const struct assist_authority *authority,
		uint64_t proposal, bool approved) {
	if (!owner || authority != owner || proposal != id || fd != channel) {
		return false;
	}
	owner = NULL;
	channel = -1;
	bool sent = false;
	if (epoch == assist_epoch()) {
		if (approved && quiet(fd)) {
			sent = assist_approve_action(authority, proposal);
		} else {
			assist_invalidate();
		}
	}
	unsigned char result = sent;
	send(fd, &result, 1, MSG_NOSIGNAL | MSG_DONTWAIT);
	return sent;
}
