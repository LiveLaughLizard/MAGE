#!/usr/bin/env bash
# Called only from the private GTK fixture in assist-form.sh.
set -euo pipefail
[[ $HOME == /tmp/mage-form.* && $PWD == "$HOME" && -s second ]]
for tool in magick xwd tesseract; do
    if ! command -v "$tool" >/dev/null; then
        for path in /nix/store/*/bin/"$tool"; do
            [[ -x $path ]] || continue
            export PATH="${path%/*}:$PATH"
            break
        done
    fi
done
for eng in /nix/store/*-tesseract-*/share/tessdata/eng.traineddata; do
    if [[ -r $eng ]]; then export TESSDATA_PREFIX="${eng%/*}"; break; fi
done
export MAGE_BASE_URL=http://127.0.0.1:9/v1 OMP_THREAD_LIMIT=1
icd=/run/opengl-driver/share/vulkan/icd.d/lvp_icd.x86_64.json
if [[ -r $icd ]]; then export VK_ICD_FILENAMES="$icd"; fi
mkdir project
sed -i '1i auto_title = false\nupdate_check = false\ndesktop_integration = false' config/config.toml
target=$("$XD" search --onlyvisible --name IsolatedForm)
"$BIN" assist --control 'save workflow reviewed ["type {{body}}"]'
# Keep automation utilities out of the MAGE process's PATH.
MAGE_ASSIST_UI_LANGUAGE=es-MX PATH=/nonexistent "$BIN" --dir "$HOME/project" -m custom/mock >mage.log 2>&1 &
mage=$!
trap 'kill "$mage" 2>/dev/null || :; wait "$mage" || :' EXIT
xd() { kill -0 "$mage"; timeout 8 "$XD" "$@"; }
wid=$(xd search --sync --onlyvisible --name mage | head -1)
xd windowmove "$wid" 0 0 windowsize "$wid" 1344 880
focus() {
    xd windowraise "$1" windowfocus --sync "$1"
    [[ $(xd getwindowfocus) == "$1" ]]
}
focus "$wid"
xd mousemove 10 10
wait_for() {
    for _ in {1..6}; do
        sleep .4
        xwd -root -silent | magick xwd:- -gravity south -crop 1000x600+0+0 +repage \
            -resize 200% -colorspace Gray -contrast-stretch 1%x1% png:- | \
            tesseract stdin stdout --psm 6 >handoff.txt 2>ocr.log
        if rg -iq "$1" handoff.txt; then return; fi
    done
    cat handoff.txt >&2
    exit 1
}
wait_for 'mock|message|project'
main=$wid
open_overlay() {
    focus "$main"
    xd key --delay 90 ctrl+x j
    for _ in {1..50}; do
        wid=$(xd search --onlyvisible --name '^MAGE Desktop Assist$' || :)
        [[ $wid =~ ^[0-9]+$ ]] && break
        sleep .1
    done
    [[ $wid =~ ^[0-9]+$ ]]
    [[ $wid != "$main" ]]
    focus "$wid"
}
open_overlay
wait_for 'Comando de escritorio|Detener .Esc'
xd type --delay 30 'target type exposed'
xd key Return
sleep .35
xd windowsize "$target" 640 480
focus "$target"
sleep 3.5
focus "$wid"
wait_for 'Assist may be visible'
[[ $(cat second) == hello-日本 ]]
echo 'PASS: partially visible Assist refused before review'
xd windowsize "$target" 1344 880
request() {
    xd type --delay 30 "target run workflow reviewed with $1"
    xd key Return
    sleep .35
    focus "$target"
    # Do not steal focus back while software-rendered capture is still running.
    sleep 6
    focus "$wid"
    wait_for 'Permitir una vez|Denegar'
    rg -iq 'PID|window' handoff.txt
}
request once
xd key ctrl+shift+y
focus "$target"
for _ in {1..60}; do
    [[ $(cat second) == hello-日本once ]] && break
    sleep .1
done
check() { [[ ! -e first && $(cat second) == hello-日本once ]]; }
check
echo 'PASS: GPUI approval typed once into the reviewed GTK field'
sleep 6
focus "$wid"
wait_for 'Listo'
echo 'PASS: Mexican Spanish selected the upstream Spanish completion label'
request focus
xd key ctrl+shift+y
sleep 3.5
wait_for 'Preparado'
check
echo 'PASS: no effect when focus remained on MAGE'
request pointer
xd key ctrl+shift+y
focus "$target"
xd mousemove 120 140
sleep 3.5
focus "$wid"
wait_for 'Preparado'
check
echo 'PASS: pointer movement invalidated review'
request escape
xd key Escape
sleep .8
if xd search --onlyvisible --name '^MAGE Desktop Assist$'; then exit 1; fi
focus "$main"
xd key ctrl+shift+y
check
sleep .5
open_overlay
wait_for 'Comando de escritorio|Detener .Esc'
request switching
focus "$main"
xd key --delay 90 ctrl+x t
sleep .5
if xd search --onlyvisible --name '^MAGE Desktop Assist$'; then exit 1; fi
xd key ctrl+shift+y
focus "$target"
sleep 3.5
check
echo 'PASS: Escape and tab switch discarded pending approval'
