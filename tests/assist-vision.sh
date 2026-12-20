#!/usr/bin/env bash
# Pass the binary and a local directory containing the trusted converted model,
# ordered ImageNet labels and test image. This fixture never downloads anything.
set -euo pipefail
if [[ ${1:-} != --isolated ]]; then
    exec unshare -Urnm env -i PATH="$PATH" LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-}" \
        PKG_CONFIG_PATH="$PKG_CONFIG_PATH" \
        bash "$0" --isolated "$(realpath "$1")" "$(realpath "$2")"
fi
[[ -z ${DISPLAY:-} && -z ${WAYLAND_DISPLAY:-} && -z ${HOME:-} ]]
mount -t tmpfs -o mode=1777 tmpfs /tmp/.X11-unix
umask 077
bin=$2
assets=$3
root=$(mktemp -d)
export HOME="$root" MAGE_CONFIG_DIR="$root/c" MAGE_DATA_DIR="$root/d" XDG_SESSION_TYPE=x11
cd "$root"
mkdir c d
python3 - "$assets" <<'PY'
import hashlib,json,pathlib,sys
assets=pathlib.Path(sys.argv[1])
model=assets/'squeeze.rten'
data=model.read_bytes()
assert hashlib.sha256(data).hexdigest()=='e87ad4e332b2ed1cb65f3ceaf62e8cd43e5c62c6982375f43ee448a21ff6f6fd'
assert hashlib.sha256((assets/'labels').read_bytes()).hexdigest()=='1f386e0d1cb6e28b9c2dac651c3dea6801e98ad1b41a14ce6bb1a093d72069f5'
assert hashlib.sha256((assets/'dog.jpg').read_bytes()).hexdigest()=='f3f87bb8ab3c26c7ecfd3ac60421d7f32b0503d1d6c5baf8bac42ed93d86351a'
labels=(assets/'labels').read_text().splitlines()
assert len(labels)==1000 and labels[258]=='Samoyed'
pathlib.Path('c/config.toml').write_text(f'''[desktop]
enabled=true
backend="assist"
[desktop.vision]
model={json.dumps(str(model))}
model_bytes={len(data)}
model_sha256="{hashlib.sha256(data).hexdigest()}"
labels={json.dumps(labels,ensure_ascii=False)}
[desktop.ocr]
detection_model={json.dumps(str(assets/'text-detection.rten'))}
detection_sha256="7a26239d5d0d607019e2d52f60c80a9321879f8029628e8138741b1e7562912d"
recognition_model={json.dumps(str(assets/'text-recognition.rten'))}
recognition_sha256="89f1c10de9410261c0d936ad16a4b70e67fd591f13ee3ad16c50d7186d32395c"
''')
PY
Xvfb -displayfd 3 -screen 0 512x512x24 -nolisten tcp -noreset 3>display >xvfb.log 2>&1 &
server=$!
trap 'kill "$server" 2>/dev/null || :; wait "$server" || :' EXIT
for _ in {1..100}; do [[ -s display ]] && break; kill -0 "$server"; sleep .05; done
read -r n <display
[[ $n =~ ^[0-9]+$ ]]
export DISPLAY=":$n"
magick=(/nix/store/*-imagemagick-*/bin/magick)
"${magick[0]}" "$assets/dog.jpg" -resize '512x512^' -gravity center -extent 512x512 dog.png
"${magick[0]}" dog.png -depth 8 bgra:dog.raw
read -ra flags <<<"$(pkg-config --cflags --libs x11)"
gcc -x c - -o show "${flags[@]}" <<'C'
#include <X11/Xlib.h>
#include <X11/Xatom.h>
#include <stdlib.h>
#include <stdio.h>
#include <unistd.h>
int main(void) {
    Display *d = XOpenDisplay(NULL);
    Window root = DefaultRootWindow(d);
    Window w = XCreateSimpleWindow(d,root,0,0,512,512,0,0,0);
    unsigned long pid=getpid();
    XChangeProperty(d,w,XInternAtom(d,"_NET_WM_PID",0),XA_CARDINAL,32,
                    PropModeReplace,(unsigned char*)&pid,1);
    char *data = malloc(512*512*4);
    if (!data || fread(data,4,512*512,stdin)!=512*512) return 1;
    XImage *img=XCreateImage(d,DefaultVisual(d,0),24,ZPixmap,0,data,512,512,32,0);
    XMapRaised(d,w);
    XPutImage(d,w,DefaultGC(d,0),img,0,0,0,0,512,512);
    XSetInputFocus(d,w,RevertToParent,CurrentTime);
    XSync(d,False);
    puts("ready");
    fflush(stdout);
    sleep(35);
}
C
./show <dog.raw >ready &
form=$!
trap 'kill "$form" "$server" 2>/dev/null || :; wait || :' EXIT
for _ in {1..100}; do [[ -s ready ]] && break; kill -0 "$form"; sleep .05; done
test -s ready
"$bin" assist classify | tee result
rg -q Samoyed result
kill "$form"
wait "$form" || :
font=(/nix/store/*-dejavu-fonts-*/share/fonts/truetype/DejaVuSans.ttf)
"${magick[0]}" -size 512x512 xc:white -font "${font[0]}" -pointsize 32 -fill black -gravity center -annotate 0 Continue -depth 8 bgra:label.raw
./show <label.raw >label-ready &
form=$!
for _ in {1..100}; do [[ -s label-ready ]] && break; kill -0 "$form"; sleep .05; done
test -s label-ready
"$bin" assist --json 'read Continue' | tee mark
jq -es 'any(.[]; .source=="ocr" and .x>440 and .x<560 and .y>440 and .y<560)' mark
