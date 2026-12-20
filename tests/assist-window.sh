#!/usr/bin/env bash
# Exercise the real Assist bar without inheriting a display, provider or user profile.
set -euo pipefail
if [[ ${1:-} != --isolated && ${1:-} != --bus ]]; then
    exec unshare -Urnm env -i PATH="$PATH" LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-}" \
        XDG_DATA_DIRS="${XDG_DATA_DIRS:-}" FONTCONFIG_FILE="${FONTCONFIG_FILE:-/etc/fonts/fonts.conf}" \
        bash "$0" --isolated "$(realpath "${1:-target/debug/mage}")" "${2:+$(realpath "$2")}"
fi
if [[ $1 == --isolated ]]; then
    umask 077
    export HOME
    HOME=$(mktemp -d)
    export XDG_DATA_HOME="$HOME/data" XDG_CONFIG_HOME="$HOME/config"
    exec dbus-run-session -- bash "$0" --bus "$2" "${3:-}"
fi
bin=$2
test -x "$bin"
[[ $1 == --bus && -z ${DISPLAY:-} && -z ${WAYLAND_DISPLAY:-} && $HOME == /tmp/tmp.* ]]
mount -t tmpfs -o mode=1777 tmpfs /tmp/.X11-unix
ip link set lo up
umask 077
for tool in Xvfb xdotool xwd magick tesseract; do
    if ! command -v "$tool" >/dev/null; then
        for path in /nix/store/*/bin/"$tool"; do
            [[ -x $path ]] || continue
            export PATH="${path%/*}:$PATH"
            break
        done
    fi
    command -v "$tool"
done
for eng in /nix/store/*-tesseract-*/share/tessdata/eng.traineddata; do
    if [[ -r $eng ]]; then export TESSDATA_PREFIX="${eng%/*}"; break; fi
done
root=$HOME
echo "Isolated window artifacts: $root"
cd "$root"
mkdir home config data cache runtime project
export HOME="$root/home" XDG_RUNTIME_DIR="$root/runtime" XDG_SESSION_TYPE=x11
export XDG_CONFIG_HOME="$root/config" XDG_DATA_HOME="$root/data" XDG_CACHE_HOME="$root/cache"
export MAGE_CONFIG_DIR="$root/config" MAGE_DATA_DIR="$root/data" OMP_THREAD_LIMIT=1
export MAGE_BASE_URL=http://127.0.0.1:9/v1
icd=/run/opengl-driver/share/vulkan/icd.d/lvp_icd.x86_64.json
if [[ -r $icd ]]; then export VK_ICD_FILENAMES="$icd"; fi
cat >config/config.toml <<'EOF'
auto_title = false
update_check = false
desktop_integration = false
[desktop]
enabled = true
backend = "assist"
EOF
cleanup() {
    for pid in "${app:-}" "${watcher:-}" "${server:-}"; do
        [[ -n $pid ]] || continue
        kill "$pid" 2>/dev/null || :
        wait "$pid" 2>/dev/null || :
    done
}
trap cleanup EXIT
Xvfb -displayfd 3 -screen 0 1344x880x24 -nolisten tcp -noreset 3>display >xvfb.log 2>&1 &
server=$!
for _ in {1..100}; do [[ -s display ]] && break; kill -0 "$server"; sleep .05; done
read -r n <display
[[ $n =~ ^[0-9]+$ ]]
export DISPLAY=":$n"
export MAGE_ASSIST_TRAY=1 MAGE_ASSIST_SHOW=1
start_watcher() {
python3 - <<'PY' &
import ctypes as c
from glob import glob
from pathlib import Path

# Own only the watcher name on the disposable session bus. Record the item's
# unique bus name rather than assuming which connection number it will have.
db = c.CDLL(glob('/nix/store/*-dbus-*/lib/libdbus-1.so.3')[0])
db.dbus_bus_get.restype = db.dbus_connection_pop_message.restype = c.c_void_p
db.dbus_message_new_method_return.restype = c.c_void_p
db.dbus_message_get_sender.restype = c.c_char_p
conn = c.c_void_p(db.dbus_bus_get(0, None))
watcher = b'org.kde.StatusNotifierWatcher'
assert conn and db.dbus_bus_request_name(conn, watcher, 0, None) == 1
Path('watcher').write_text(str(__import__('os').getpid()))
while db.dbus_connection_read_write(conn, 100):
    message = c.c_void_p(db.dbus_connection_pop_message(conn))
    if not message:
        continue
    if db.dbus_message_is_method_call(message, watcher, b'RegisterStatusNotifierItem'):
        name = c.c_char_p()
        assert db.dbus_message_get_args(message, None, ord('s'), c.byref(name), 0)
        assert name.value == db.dbus_message_get_sender(message)
        response = c.c_void_p(db.dbus_message_new_method_return(message))
        assert db.dbus_connection_send(conn, response, None)
        db.dbus_connection_flush(conn)
        db.dbus_message_unref(response)
        Path('item').write_bytes(name.value)
    db.dbus_message_unref(message)
PY
watcher=$!
for _ in {1..100}; do
    [[ -s watcher && $(cat watcher) == "$watcher" ]] && return
    kill -0 "$watcher"
    sleep .05
done
return 1
}
start_watcher
tray() {
    gdbus call --session --dest "$(cat item)" --object-path /StatusNotifierItem \
        --method "org.kde.StatusNotifierItem.$1" 0 0
}
"$bin" --dir "$root/project" -m custom/mock >mage.log 2>&1 &
app=$!
xd() { kill -0 "$server" "$app"; timeout 8 xdotool "$@"; }
for _ in {1..200}; do
    ids=$(xd search --onlyvisible --name mage || :)
    [[ -n $ids ]] && break
    sleep .1
done
wid=${ids%%$'\n'*}
test -n "$wid"
xd windowfocus "$wid" windowmove "$wid" 0 0 windowsize "$wid" 1344 880
xd mousemove 2 2
shot() {
    for _ in {1..5}; do
        sleep .4
        kill -0 "$server" "$app"
        xwd -root -silent | magick xwd:- -gravity south -crop 820x600+0+0 +repage \
            -resize 225% -colorspace Gray -contrast-stretch 1%x1% png:- | \
            tesseract stdin stdout --psm 6 >"$1.txt" 2>>ocr.log
        if rg -iq "$2" "$1.txt" && ! rg -iq "${3:-a^}" "$1.txt"; then
            echo "PASS: $1"
            return
        fi
    done
    cat "$1.txt" >&2
    exit 1
}
shot normal '[a-z]{3}' 'Stop .Esc|Desktop command'
original_item=$(cat item)
kill "$watcher"
wait "$watcher" || :
start_watcher
for _ in {1..100}; do
    [[ -s item && $(cat item) != "$original_item" ]] && break
    sleep .1
done
[[ -s item && $(cat item) != "$original_item" ]]
echo 'PASS: tray host restarted and the running app registered again'
main=$wid
overlay() {
    for _ in {1..50}; do
        id=$(xd search --onlyvisible --name '^MAGE Desktop Assist$' || :)
        [[ $id =~ ^[0-9]+$ && $id != "$main" ]] && break
        sleep .1
    done
    [[ $id =~ ^[0-9]+$ && $id != "$main" ]]
    test "$(xd getwindowpid "$id")" = "$(xd getwindowpid "$main")"
    xd windowfocus "$id"
}
"$bin" assist --json --show | rg '"done"'
if "$bin" assist --show resume; then exit 1; fi
overlay
if [[ -n ${3:-} ]]; then
    node - "$3/app/visibility.js" > visibility.json <<'JS'
const {onTop, everywhere} = require(process.argv[2]);
const state = {};
const win = {
    setAlwaysOnTop: (enabled, level) => state.above = enabled && level === 'floating',
    setVisibleOnAllWorkspaces: enabled => state.everywhere = enabled,
};
onTop(win, 'linux');
everywhere(win);
console.log(JSON.stringify(state));
JS
    python3 - "$id" <<'PY'
import ctypes as c, json, sys
x = c.CDLL('libX11.so.6')
x.XOpenDisplay.restype = c.c_void_p
d = c.c_void_p(x.XOpenDisplay(None))
assert d
def atom(name):
    return x.XInternAtom(d, name.encode(), 0)
def values(name):
    data = c.POINTER(c.c_ulong)()
    kind, size, count, left = c.c_ulong(), c.c_int(), c.c_ulong(), c.c_ulong()
    assert not x.XGetWindowProperty(d, int(sys.argv[1]), atom(name), 0, 64, 0, 0,
        c.byref(kind), c.byref(size), c.byref(count), c.byref(left), c.byref(data))
    assert size.value == 32, name
    return [n & 0xffffffff for n in data[:count.value]]
actual = dict(above=atom('_NET_WM_STATE_ABOVE') in values('_NET_WM_STATE'),
              everywhere=values('_NET_WM_DESKTOP') == [0xffffffff])
assert actual == json.load(open('visibility.json')) == dict(above=True, everywhere=True), actual
print('PASS: separate X11 overlay matches OpenSky Linux visibility requests')
PY
fi
xd windowunmap "$main"
shot bar 'Stop .Esc|Desktop command'
xd windowmap "$main"
xd windowraise "$id" windowfocus "$id"
# Locate controls in the actual GPUI window, independent of font metrics.
editor_click() {
    local point
    for _ in {1..5}; do
        sleep .35
        xwd -id "$id" -silent | magick xwd:- -resize 300% -colorspace Gray \
            -contrast-stretch 1%x1% png:- | tesseract stdin stdout --psm 6 tsv >editor.tsv 2>>ocr.log
        point=$(awk -v word="$1" 'tolower($12) ~ ("^"word"[^a-z]*$") {print int(($7+$9/2)/3),int(($8+$10/2)/3);exit}' editor.tsv)
        if [[ -n $point ]]; then
            xd mousemove --window "$id" $point click 1
            sleep .25
            return
        fi
    done
    cat editor.tsv >&2
    exit 1
}
editor_click workflows
xd type sample
editor_click command
xd type 'type private'
editor_click add
editor_click save
test "$("$bin" assist 'list workflows')" = 'No saved workflows'
xd key ctrl+a BackSpace
xd type wait
editor_click add
editor_click save
test "$("$bin" assist 'list workflows')" = sample
editor_click new
editor_click sample
editor_click command
xd type 'press tab'
editor_click replace
editor_click save
"$bin" assist 'dry-run workflow sample' | rg -i press
editor_click run
shot staged 'run workflow sample'
xd key ctrl+shift+j
shot staged_preview 'Workflow dry run'
xd key ctrl+a BackSpace
echo 'PASS: workflow editor validation, save, reopen, replace and run staging'
xd key ctrl+shift+h
shot setup 'Audio|OCR|WebM'
xd type 'list w'
xd key ctrl+shift+l
shot suggest 'list workflows'
xd key ctrl+a BackSpace
xd type 'type private'
xd key ctrl+shift+j
shot preview 'character|type [0-9]'
xd key ctrl+a BackSpace
xd type 'transcribe 1'
xd key Return
shot review 'Allow once|Deny'
if "$bin" assist --show; then exit 1; fi
xd key ctrl+shift+p
shot pause 'Paused|Resume' 'Allow once|Deny'
test -d data/assist/paused
xd key ctrl+shift+y
shot stale 'Paused|Resume' 'Approved|Allow once'
xd key ctrl+shift+r
shot resume 'Ready' 'Allow once'
test ! -e data/assist/paused
xd type 'transcribe 1'
xd key Return
shot pending 'Allow once|Deny'
tray Activate
shot stopped 'Ready' 'Allow once|Deny'
test ! -e data/assist/paused
tray SecondaryActivate
shot external 'Paused|Resume'
test -d data/assist/paused
"$bin" assist resume
shot active 'Ready'
xd key Escape
sleep .5
if xd search --onlyvisible --name '^MAGE Desktop Assist$'; then exit 1; fi
id=$main
xd windowfocus "$id"
shot escaped '[a-z]{3}' 'Stop .Esc|Desktop command'
"$bin" assist --json --show | rg '"done"'
overlay
xd key Escape
sleep .5
xd windowfocus "$main"
# Simulate a separate writer with the bar closed. An orphaned partial alone
# must not cause an active recording warning.
mkdir -p data/assist/recordings
touch data/assist/recordings/11111111-1111-4111-8111-111111111111.22222222-2222-4222-8222-222222222222.part
banner() {
    for _ in {1..8}; do
        sleep .4
        xwd -root -silent | magick xwd:- -crop 1344x150+0+0 +repage \
            -resize 225% -colorspace Gray png:- | \
            tesseract stdin stdout --psm 6 >banner.txt 2>>ocr.log
        if rg -iq 'RECORDING.*Desktop Assist' banner.txt; then
            if [[ $1 == active ]]; then echo "PASS: recording banner"; return; fi
        elif [[ $1 == idle ]] && rg -iq 'mage|mock|tab|new|project' banner.txt; then
            echo "PASS: recording ended"
            return
        fi
    done
    cat banner.txt
    exit 1
}
exec 9<data/assist/recordings
flock -x 9
banner active
flock -u 9
banner idle
# Select settings using the real text positions, independent of the theme's font size.
click_label() {
    local point
    for _ in {1..5}; do
        sleep .4
        xwd -root -silent | magick xwd:- -resize 200% -colorspace Gray -contrast-stretch 1%x1% png:- | \
            tesseract stdin stdout --psm 11 tsv >settings.tsv 2>>ocr.log
        # Match the selector or the indented option, not words in the help.
        point=$(awk -v word="$1" -v side="$2" '
            $12==word && ((side=="left" && $7<600) ||
                          (side=="right" && $7>1800) ||
                          (side=="option" && $7>710 && $7<790)) {
                print int(($7+$9/2)/2),int(($8+$10/2)/2)
            }' settings.tsv | sort -nk2 | sed -n '1p')
        if [[ -n $point ]]; then
            read -r x y <<<"$point"
            echo "Selecting $1 at $x $y"
            xd mousemove "$x" "$y" click 1
            return
        fi
    done
    awk -F '\\t' '$12!="" {print $7,$8,$12}' settings.tsv >&2
    exit 1
}
xd key ctrl+comma
click_label Assist left
click_label Automatic right
click_label English option
sleep 3
click_label Automatic right
click_label English option
sleep 1
sleep .5
python3 - <<'PY'
import tomllib
with open('config/config.toml', 'rb') as f:
    config = tomllib.load(f)['desktop']
assert config == {'enabled':True, 'backend':'assist', 'language':'en', 'ui_language':'en'}, config
print('PASS: both language settings preserved backend opt-in')
PY
if rg -l 'type private|transcribe 1' data config; then exit 1; fi
