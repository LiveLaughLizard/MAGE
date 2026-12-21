#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -f "$tmp/test" "$tmp/client"; rmdir "$tmp"' EXIT
cc -std=c11 -Wall -Wextra -Werror -DWLR_USE_UNSTABLE "$@" \
	guard.c test.c $(pkg-config --cflags --libs wayland-server) -o "$tmp/test"
"$tmp/test"
cc -std=c11 -Wall -Wextra -Werror -DWLR_USE_UNSTABLE "$@" \
	guard.c live.c client.c -lwlroots-0.20 \
	$(pkg-config --cflags --libs wayland-client wayland-server xkbcommon) -o "$tmp/client"
timeout 10 "$tmp/client"
