# Conditional input gate for Sway 1.12 / wlroots 0.20

This patch adds a compositor-private dispatch path for **one reviewed action**:
a primary click at the current pointer, a vertical wheel event (1–10 steps
in either direction), a plain key pair, up to 32 lowercase ASCII letters,
digits or spaces, or a straight same-surface drag. The experimental portal
is local to this compositor. It does not expose a Wayland global, a Sway IPC
command or a general RemoteDesktop grant. Stock desktops remain unsupported.

From a clean Sway 1.12 source tree, with `gate` set to this directory:

```sh
mkdir sway/assist
cp "$gate"/{guard,live,bridge,confirm}.[ch] "$gate"/portal.c sway/assist/
patch --fuzz=0 -p1 < "$gate/sway-1.12.patch"
patch --fuzz=0 -p1 < "$gate/confirm.patch"
patch --fuzz=0 -p1 < "$gate/portal.patch"
```

Build Sway normally with Meson. The patch compiles the gate, exposes the real
default seat operation internally, and invalidates on Sway input activity,
seat operation end, seat destruction, session lock, transaction application
and output management events. `live.c` watches grabs, session activation and
destruction, revocation and expiry. `guard.c` watches focus and target lifetime
including commits. All these checks are intentionally conservative.

## Opt-in hardware test

On NixOS, build the unwrapped compositor without the integration fixtures
from the repository root. This does not register a display manager session.

```sh
mkdir -p ~/.local/opt/mage-sway-test
nix-build contrib/assist-sway -o ~/.local/opt/mage-sway-test/sway
```

`test-config` opens Konsole (required on PATH). Super+Enter opens another
terminal and Super+Shift+E exits. Run from a separate text login with
`dbus-run-session` rather than inside Plasma. This does not enable input
on KWin.

Use a separate test login with a single native, unrotated DRM output, one
seat and a physical libinput keyboard. Set `seat * keyboard_grouping none`
in that session's config. Use Linux with `SO_PEERPIDFD` and accessible
`/proc/PID/exe`. Use absolute paths to actual executables, not wrappers:

```sh
MAGE_SWAY_CLIENT=/trusted/bin/mage /trusted/bin/sway -c /path/to/test-config
# In a terminal in that session:
MAGE_SWAY_COMPOSITOR=/trusted/bin/sway /trusted/bin/mage assist --control 'sway click'
```

Start with a harmless, static native Wayland test window. Approve in the
terminal, then focus the window and position the pointer within three seconds.
Release all keys and buttons. Press and release **F11** to reveal the
compositor's review. Check both PIDs, the pointer, visible window and exact
action. After the banner has been presented for at least 750 ms, press and
release **F12** only if they match. Otherwise move the pointer or wait.
The entire review expires after ten seconds. A changing surface, even a
blinking caret, can invalidate it. Do not use this for secrets or sensitive
targets. A banner drawn by an application cannot itself authorize anything.

This trusts the local login, kernel, compositor, keyboard and installed
binaries. Executable identity and a live process descriptor are not isolation
from hostile code with the same user's privileges. Do not enable the listener
in an untrusted session. Replacing the client executable requires restarting
the test compositor. Physical confirmation remains unverified on hardware.

## Trusted backend contract

Only compositor-owned code may call `live.h`, on the compositor event loop.
There is no safe way to fill in these hooks with a caller-provided boolean,
PID, session path, screenshot hash or ordinary RemoteDesktop permission.

1. Authenticate the portal peer, application and session, enforce single-seat
   pointer permission (and keyboard permission for keys) and bind a fresh,
   compositor-attested capture to the
   exact output, scene generation, target, pointer and `assist_epoch()` at
   capture. Use live compositor references, never client-supplied pointers.
   Retain them or reject if they have been destroyed before review.
2. Call `assist_review_action` with that immutable binding, nonzero session and
   frame IDs, a globally increasing proposal ID, exact layout and surface-local
   coordinates, and an absolute monotonic deadline at most ten seconds away.
   Only one review may be active. Keep the authority and its dedicated signal
   alive through completion. Emit `revoked` synchronously **before** releasing
   resources on cancellation, disconnect, stop, permission loss or teardown.
   Invalidate on any other policy, scene, capture, output or input changes
   not covered by the hooks. Never retry a failed approval with old evidence.
3. Obtain independent, trusted user confirmation of this exact action and
   frame. Call `assist_approve_action` with the same authority and proposal.
   Its `consume` callback must atomically validate and spend the matching
   one-use grant, checking current session, peer, policy, target, frame,
   deadline, cancellation and outstanding input. Fail closed on uncertainty.
   It must not block, round-trip to a process, pump events or defer delivery.
   The compositor cannot infer unprocessed hardware events or remote revocation.
4. Immediately after consumption the gate rechecks policy, activity, focus,
   hit test, cursor and grabs, disarms, then sends the reviewed wlroots
   events synchronously. Success means attempted protocol
   delivery, not that a client acted. There is no warp, Sway binding, generic
   input fallback or second action.

## Private proposal transport

`portal.c` listens at `$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY.mage` only with
`MAGE_SWAY_CLIENT` set. Each `SOCK_SEQPACKET` connection carries one
challenge (session, activity epoch, proposal) and one `MAG1` or `MAG2`
proposal. The compositor resolves the target itself. The review is of the
live display, not an earlier portal screenshot. `confirm.c` requires a
freshly presented banner and physical approval. The socket cannot authorize
input. Call
`assist_decide` on the compositor thread with the same descriptor, authority
and proposal, including on cancellation, timeout or disconnect (deny), then
close the descriptor. Never reuse it. Do not retry an ambiguous response.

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
the instrumented build: its approval is synthetic. To run the Rust peer,
compile `rustc --edition 2024 --cfg integration proposal.rs -o /absolute/path/to/peer` and
set `MAGE_TEST_BRIDGE` to that executable when running `integration.sh`.
Set `MAGE_TEST_PORTAL_BIN` to the absolute path of a built MAGE binary to
exercise the terminal challenge, executable checks, refusal and test delivery.
After the clean compositor smoke test, the test build substitutes a headless
session and keyboard for physical hardware. It checks the displayed banner,
refuses an early F12 and accepts a delayed F12 through the real key handler.
