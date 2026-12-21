#!/usr/bin/env bash
# Run inside a private mount namespace with TMPDIR on an executable tmpfs.
# Pass the path to an unmodified Sway 1.12 source tree. Only copies are built.
set -euo pipefail
ulimit -c 0
gate=$(realpath "$(dirname "$0")")
mage=${MAGE_TEST_PORTAL_BIN:+$(realpath "$MAGE_TEST_PORTAL_BIN")}
source=$(realpath "${1:?Pass a clean Sway 1.12 source tree.}")
work=$(realpath "$(mktemp -d)")
pid=
cleanup() {
	if [[ -n $pid ]]; then
		kill "$pid" 2>/dev/null || true
		wait "$pid" || true
	fi
	rm -r -- "$work"
}
trap cleanup EXIT
cd "$work"
cp -R "$source" src
chmod -R u+w src
cd src
mkdir sway/assist
cp "$gate"/{guard,live,bridge,confirm}.[ch] "$gate"/portal.c sway/assist/
patch --fuzz=0 -p1 < "$gate/sway-1.12.patch"
patch --fuzz=0 -p1 < "$gate/confirm.patch"
patch --fuzz=0 -p1 < "$gate/portal.patch"
meson setup build -Doptimization=1 -Db_ndebug=false -Dswaybar=false -Dswaynag=false \
	-Dman-pages=disabled -Dtray=disabled --wrap-mode=nofallback
ninja -C build -j "${JOBS:-4}" sway/sway
bash "$gate/test.sh" -I"$PWD/include" -I"$PWD/build/include" -I"$PWD/build/protocols" \
	$(pkg-config --cflags wlroots-0.20 libinput libdrm pixman-1 pangocairo json-c) \
	$(pkg-config --libs-only-L wlroots-0.20)

mkdir -m700 "$work/home"
printf 'xwayland disable\nswaybg_command -\ndefault_border none\nseat * keyboard_grouping none\n' > "$work/config"
start() {
	mkdir -m700 "$work/$1"
	private=(env -i PATH="$PATH" HOME="$work/home" XDG_RUNTIME_DIR="$work/$1" \
		WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_RENDERER=pixman)
	local extra=()
	if [[ $1 == portal ]]; then
		extra=(MAGE_TEST_PORTAL=1 MAGE_SWAY_CLIENT="$mage")
	fi
	"${private[@]}" "${extra[@]}" MAGE_TEST_BRIDGE="${MAGE_TEST_BRIDGE:-}" build/sway/sway -c "$work/config" &
	pid=$!
	for ((i=0; i<200; ++i)); do
		kill -0 "$pid"
		for socket in "$work/$1"/wayland-*; do
			[[ -S $socket && $socket != *.mage &&
				( $1 != portal || -S $socket.mage ) ]] && return 0
		done
		sleep .025
	done
	echo "The $1 compositor did not publish the expected sockets." >&2
	ls -l "$work/$1" >&2
	return 1
}
stop() {
	kill -TERM "$pid"
	wait "$pid"
	pid=
}
# Smoke-test the actual patch before adding any test-only code.
start production
stop
cp "$gate/integration-backend.c" sway/assist/
sed -i '/^#include "confirm.h"/a bool fixture_confirm(const struct assist_review *);' sway/assist/portal.c
sed -i 's/!assist_confirm_start(/!fixture_confirm(/' sway/assist/portal.c
# Simulate only the missing hardware boundaries in the disposable build.
# Keep the real scene, renderer, key handler and authorization path.
sed -i '
	/^static bool physical(/i static struct wlr_session *fixture_session;
	s/server\.session\([^_]\)/fixture_session\1/g
	/struct seat_config \*sc = seat_get_config(seat);/i if (fixture_session) return device && !device->group;
	s/!wlr_output_is_drm(\([^)]*\))/(!fixture_session \&\& !wlr_output_is_drm(\1))/g
' sway/assist/confirm.c
cat "$gate/integration-confirm.c" >> sway/assist/confirm.c
sed -i "/'assist\/live.c',/a\\\t'assist/integration-backend.c'," sway/meson.build
sed -i '/wl_display_run(server->wl_display);/i\\	void integration_start(void); integration_start();' sway/server.c
ninja -C build -j "${JOBS:-4}" sway/sway
xml=$(pkg-config --variable=pkgdatadir wayland-protocols)/stable/xdg-shell/xdg-shell.xml
wayland-scanner client-header "$xml" "$work/xdg-shell.h"
wayland-scanner private-code "$xml" "$work/xdg-shell.c"
cc -O1 -Wall -Werror -I"$work" "$gate/integration-client.c" "$work/xdg-shell.c" \
	$(pkg-config --cflags --libs wayland-client) -o "$work/client"
start fixture
timeout 10 "${private[@]}" WAYLAND_DISPLAY="$socket" "$work/client"
stop
if [[ -n $mage ]]; then
	start portal
	[[ $socket != *.mage && -S $socket.mage ]]
	mkdir -m700 "$work/settings" "$work/data"
	printf '[desktop]\nenabled = true\nbackend = "assist"\n' > "$work/settings/config.toml"
	private+=(WAYLAND_DISPLAY="${socket##*/}" XDG_SESSION_TYPE=wayland
		MAGE_CONFIG_DIR="$work/settings" MAGE_DATA_DIR="$work/data")
	timeout 24 "${private[@]}" MAGE_TEST_PORTAL=1 "$work/client" &
	target=$!
	timeout 20 "${private[@]}" MAGE_SWAY_COMPOSITOR="$PWD/build/sway/sway" \
		python3 "$gate/integration-cli.py" "$mage"
	wait "$target"
	stop
fi
