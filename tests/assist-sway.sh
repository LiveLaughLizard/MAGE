#!/usr/bin/env bash
# Check refusal on a new headless compositor, never on a desktop session.
set -euo pipefail
umask 077
bin=$(realpath "${1:-target/debug/mage}")
units=${2:+$(realpath "$2")}
test -x "$bin"
unset DISPLAY WAYLAND_SOCKET WAYLAND_DISPLAY SWAYSOCK DBUS_SESSION_BUS_ADDRESS
for tool in sway swaymsg gtk3-demo; do
    if ! command -v "$tool" >/dev/null; then
        for path in /nix/store/*/bin/"$tool"; do
            [[ -x $path ]] || continue
            export PATH="${path%/*}:$PATH"
            break
        done
    fi
    command -v "$tool"
done
root=$(mktemp -d /tmp/mage-sway.XXXXXXXX)
echo "Private compositor logs: $root"
export HOME="$root" XDG_RUNTIME_DIR="$root/run" XDG_SESSION_TYPE=wayland
export MAGE_CONFIG_DIR="$root/config" MAGE_DATA_DIR="$root/data"
mkdir "$XDG_RUNTIME_DIR" "$MAGE_CONFIG_DIR" "$MAGE_DATA_DIR"
printf '[desktop]\nenabled = true\nbackend = "assist"\n' >"$MAGE_CONFIG_DIR/config.toml"
printf 'xwayland disable\noutput HEADLESS-1 resolution 1024x768\n' >"$root/sway.conf"
env -i PATH="$PATH" HOME="$HOME" XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR" WLR_BACKENDS=headless \
    WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 sway -c "$root/sway.conf" >"$root/log" 2>&1 &
server=$!
# The EXIT trap calls cleanup on both success and failure.
# shellcheck disable=SC2329
cleanup() {
    for pid in "${app:-}" "$server"; do
        [[ -n $pid ]] || continue
        kill "$pid" 2>/dev/null || :
        wait "$pid" 2>/dev/null || :
    done
}
trap cleanup EXIT
for _ in {1..100}; do
    kill -0 "$server"
    sockets=("$XDG_RUNTIME_DIR"/sway-ipc.*.sock)
    displays=("$XDG_RUNTIME_DIR"/wayland-?)
    if [[ -S ${sockets[0]} && -S ${displays[0]} ]]; then break; fi
    sleep .05
done
[[ ${#sockets[@]} == 1 && -S ${sockets[0]} && -S ${displays[0]} ]]
export SWAYSOCK="${sockets[0]}" WAYLAND_DISPLAY="${displays[0]##*/}"
msg() { timeout 4 swaymsg -s "$SWAYSOCK" "$@"; }
GDK_BACKEND=wayland NO_AT_BRIDGE=1 gtk3-demo >"$root/app" 2>&1 &
app=$!
focused() {
    msg -rt get_tree | jq -e --argjson pid "$app" '..|objects|select(.focused and .shell=="xdg_shell" and .pid==$pid)' >/dev/null
}
for _ in {1..100}; do focused && break; sleep .05; done
focused
guard() { timeout 6 "$bin" assist --control 'portal guard'; }
guard | rg 'stable.*Input blocked'
if [[ -n $units ]]; then
    MAGE_TEST_SWAY=1 "$units" private_sway_reviewed_binding --ignored --nocapture |
        sed -n '/test result:/p' | rg '1 passed'
fi
refuse() {
    (sleep .45; msg "$1" >/dev/null) &
    local trigger=$!
    if guard >"$root/result" 2>&1; then cat "$root/result"; exit 1; fi
    wait "$trigger"
    cat "$root/result"
    rg -iq "$2" "$root/result"
}
refuse 'workspace 2; workspace 1' 'desktop event'
focused
refuse 'seat seat0 cursor move 10 10' 'Seat activity or topology change detected'
msg exit >/dev/null 2>&1 || :
for _ in {1..100}; do
    if ! kill -0 "$server" 2>/dev/null && ! kill -0 "$app" 2>/dev/null; then exit 0; fi
    sleep .05
done
exit 1
