#!/usr/bin/env bash
# Compare successive frames with GStreamer's blinking reference, then revoke the source.
set -euo pipefail
bin=$(realpath "$1")
test -x "$bin"
source_node() {
    if [[ $MAGE_TEST_PIPEWIRE_FORMAT == DMA-NV12 ]]; then
        exec "$dma_source" "$1"
    fi
    exec gst-launch-1.0 -q videotestsrc pattern=blink is-live=true ! "$caps" ! \
        pipewiresink mode=provide stream-properties="props,node.name=$1,media.class=Video/Source"
}
check_format() (
export MAGE_TEST_PIPEWIRE_FORMAT=$1
echo "Testing PipeWire capture: $1"
caps="video/x-raw,format=$1,width=320,height=240,framerate=3/1"
case "$1" in
    YUY2|UYVY|I420|YV12|NV12|NV21) caps+=,colorimetry=bt601 ;;
esac
root=$(mktemp -d /tmp/mage-pipewire.XXXXXXXX)
export HOME="$root" XDG_RUNTIME_DIR="$root" PIPEWIRE_RUNTIME_DIR="$root"
export PIPEWIRE_REMOTE=pipewire-0 MAGE_TEST_PIPEWIRE_SOCKET="$root/pipewire-0"
unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS PIPEWIRE_CORE PIPEWIRE_CONFIG_DIR PIPEWIRE_CONFIG_NAME
pipewire >"$root/log" 2>&1 &
server=$!
cleanup() {
    for pid in "${test_pid:-}" "${source_pid:-}" "${other_pid:-}" "$server"; do
        [[ -n $pid ]] || continue
        kill "$pid" 2>/dev/null || :
        wait "$pid" 2>/dev/null || :
    done
}
trap cleanup EXIT
for _ in {1..100}; do [[ -S $MAGE_TEST_PIPEWIRE_SOCKET ]] && break; kill -0 "$server"; sleep .05; done
test -S "$MAGE_TEST_PIPEWIRE_SOCKET"
source_node PrivateScreen &
source_pid=$!
for _ in {1..60}; do
    kill -0 "$source_pid"
    id=$(timeout 5 pw-dump | jq -r '.[] | select(.type=="PipeWire:Interface:Node" and .info.props."node.name"=="PrivateScreen") | .id')
    [[ -n $id ]] && break
    sleep .05
done
[[ $id =~ ^[0-9]+$ ]]
export MAGE_TEST_PIPEWIRE_NODE=$id
source_node OtherScreen &
other_pid=$!
# No session manager runs here. Give both sources identical content and format.
connect_source() {
    "$bin" --ignored --exact assist::portal::pixels::tests::private_frame_and_removal --nocapture &
    test_pid=$!
    for _ in {1..80}; do
        input=$(pw-link -i | awk '/^MageMonitor:/ {print $1}')
        output=$(pw-link -o | awk -v name="$1:" 'index($1,name)==1 {print $1}')
        [[ -n $input && -n $output ]] && break
        kill -0 "$test_pid"
        sleep .05
    done
    [[ -n $input && -n $output ]]
    pw-link "$output" "$input"
}
export MAGE_TEST_WRONG_LINK=1
connect_source OtherScreen
wait "$test_pid"
unset test_pid MAGE_TEST_WRONG_LINK
test ! -e "$MAGE_TEST_PIPEWIRE_SOCKET.ready"
connect_source PrivateScreen
for _ in {1..120}; do
    [[ -e $MAGE_TEST_PIPEWIRE_SOCKET.ready ]] && break
    kill -0 "$test_pid"
    sleep .05
done
test -e "$MAGE_TEST_PIPEWIRE_SOCKET.ready"
kill "$source_pid"
wait "$source_pid" || :
unset source_pid
wait "$test_pid"
unset test_pid
kill -0 "$server"
)
if [[ ${2:-} == --dmabuf ]]; then
    dma_source=$(mktemp)
    trap 'unlink "$dma_source"' EXIT
    extra=()
    if [[ ${MAGE_TEST_EXPLICIT:-} == 1 ]]; then
        cc -pthread tests/assist-explicit.c $(pkg-config --cflags --libs libpipewire-0.3 gbm libdrm) -o "$dma_source"
        check_format DMA-NV12
        exit
    elif [[ -n ${MAGE_TEST_RENDER_NODE:-} ]]; then
        extra=(-DUSE_GBM $(pkg-config --cflags --libs gbm egl glesv2))
        echo "Testing GBM export on $MAGE_TEST_RENDER_NODE"
    fi
    cc "$(dirname "$0")/assist-dmabuf.c" -o "$dma_source" "${extra[@]}" $(pkg-config --cflags --libs libpipewire-0.3)
    check_format DMA-NV12
    exit
fi
for format in I420 YV12 NV12 NV21 RGB BGR RGBx BGRx xRGB xBGR RGBA BGRA ARGB ABGR GRAY8 YUY2 UYVY; do
    check_format "$format"
done
