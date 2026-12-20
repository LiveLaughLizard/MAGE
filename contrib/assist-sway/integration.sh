#!/usr/bin/env bash
# Run inside a private mount namespace with TMPDIR on an executable tmpfs.
# Pass the path to an unmodified Sway 1.12 source tree. Only copies are built.
set -euo pipefail
ulimit -c 0
gate=$(realpath "$(dirname "$0")")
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
cp "$gate"/{guard,live}.[ch] sway/assist/
patch --fuzz=0 -p1 < "$gate/sway-1.12.patch"
meson setup build -Doptimization=1 -Db_ndebug=false -Dswaybar=false -Dswaynag=false \
	-Dman-pages=disabled -Dtray=disabled --wrap-mode=nofallback
ninja -C build -j "${JOBS:-4}" sway/sway
bash "$gate/test.sh" -I"$PWD/include" -I"$PWD/build/include" -I"$PWD/build/protocols" \
	$(pkg-config --cflags wlroots-0.20 libinput libdrm pixman-1 pangocairo json-c) \
	$(pkg-config --libs-only-L wlroots-0.20)

mkdir -m700 "$work/home"
printf 'xwayland disable\nswaybg_command -\ndefault_border none\n' > "$work/config"
start() {
	mkdir -m700 "$work/$1"
	private=(env -i PATH="$PATH" HOME="$work/home" XDG_RUNTIME_DIR="$work/$1" \
		WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_RENDERER=pixman)
	"${private[@]}" build/sway/sway -c "$work/config" &
	pid=$!
	for ((i=0; i<200; ++i)); do
		kill -0 "$pid"
		for socket in "$work/$1"/wayland-*; do
			[[ -S $socket ]] && return 0
		done
		sleep .025
	done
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
