#ifndef ASSIST_SWAY_BRIDGE_H
#define ASSIST_SWAY_BRIDGE_H

#include "live.h"

// Only the requested action is client data. The compositor owns the target
// and all three identifiers. assist_propose consumes and verifies this packet.
bool assist_peek_action(int fd, struct assist_review *review);

// Each connected SOCK_SEQPACKET descriptor is issued for one frame and
// proposal by the trusted backend. Both calls take place on the Sway thread.
// The backend owns the descriptor and must close it on every terminal path.
bool assist_propose(int fd, const struct assist_authority *authority,
		const struct assist_review *expected);
bool assist_decide(int fd, const struct assist_authority *authority,
		uint64_t proposal, bool approved);

#endif
