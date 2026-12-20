# Conditional click gate for Sway 1.12 / wlroots 0.20

This patch adds a compositor-private dispatch path for **one primary click at
the current pointer position**. It installs no IPC command, public Wayland
global or portal backend. **Stock Sway, stock portals and MAGE cannot invoke
it.** Without a cooperating trusted backend the patch sends no clicks.

From a clean Sway 1.12 source tree, with `gate` set to this directory:

```sh
mkdir sway/assist
cp "$gate"/guard.[ch] "$gate"/live.[ch] sway/assist/
patch --fuzz=0 -p1 < "$gate/sway-1.12.patch"
```

Build Sway normally with Meson. The patch compiles the gate, exposes the real
default seat operation internally, and invalidates on Sway input activity,
seat operation end, seat destruction, session lock, transaction application
and output management events. `live.c` watches grabs, session activation and
destruction, revocation and expiry. `guard.c` watches focus and target lifetime
including commits. All these checks are intentionally conservative.

## Trusted backend contract

Only compositor-owned code may call `live.h`, on the compositor event loop.
There is no safe way to fill in these hooks with a caller-provided boolean,
PID, session path, screenshot hash or ordinary RemoteDesktop permission.

1. Authenticate the portal peer, application and session, enforce single-seat
   pointer permission and bind a fresh, compositor-attested capture to the
   exact output, scene generation, target, pointer and `assist_epoch()` at
   capture. Use live compositor references, never client-supplied pointers.
   Retain them or reject if they have been destroyed before review.
2. Call `assist_review_click` with that immutable binding, nonzero session and
   frame IDs, a globally increasing proposal ID, exact layout and surface-local
   coordinates, and an absolute monotonic deadline at most ten seconds away.
   Only one review may be active. Keep the authority and its dedicated signal
   alive through completion. Emit `revoked` synchronously **before** releasing
   resources on cancellation, disconnect, stop, permission loss or teardown.
   Invalidate on any other policy, scene, capture, output or input changes
   not covered by the hooks. Never retry a failed approval with old evidence.
3. Obtain independent, trusted user confirmation of this exact action and
   frame. Call `assist_approve_click` with the same authority and proposal.
   Its `consume` callback must atomically validate and spend the matching
   one-use grant, checking current session, peer, policy, target, frame,
   deadline, cancellation and outstanding input. Fail closed on uncertainty.
   It must not block, round-trip to a process, pump events or defer delivery.
   The compositor cannot infer unprocessed hardware events or remote revocation.
4. Immediately after consumption the gate rechecks policy, activity, focus,
   hit test, cursor and grabs, disarms, then sends wlroots pointer press,
   frame, release and frame synchronously. Success means attempted protocol
   delivery, not that a client acted. There is no warp, Sway binding, generic
   input fallback or second action.

## Isolated checks

From this directory run `bash test.sh @/path/to/include-flags` with a compiler
response file containing the configured Sway source and generated include
paths (including layer shell), dependency flags and any required `-L` path
for wlroots 0.20. The script uses `pkg-config` for Wayland and `timeout`.
`test.c` records guard calls. `client.c` uses an anonymous socket pair, a real
wlroots seat, mapped shared-memory surface and Wayland pointer client. It
checks refusal, cancellation, stale reviews, expiry, replay and one ordered
button pair. Only the fixture substitutes Sway hit testing, policy and grant
consumption. It never connects to a desktop. This does not test an installed
patched compositor or establish trust in a real portal backend.

`bash integration.sh /path/to/clean/sway-1.12` builds and runs the linked
patch, then builds a separate test-only backend and an XDG client. Run it
in the Sway build environment in a private mount namespace with a short,
executable tmpfs `TMPDIR` (for example `/tmp/gs.XXXX` after `mktemp -d`).
Long paths can exceed the Wayland socket limit. The test starts a private
headless compositor with no inherited desktop connection. Never install
the instrumented build: its approval is synthetic.
