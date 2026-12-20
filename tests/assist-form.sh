#!/usr/bin/env bash
# Run native GTK input and CLI review checks in disposable X11 and D-Bus sessions.
set -euo pipefail
if [[ ${1:-} != --isolated ]]; then
    reference=
    if [[ -n ${2:-} ]]; then reference=$(realpath "$2"); fi
    exec unshare -Urnm env -i PATH="$PATH" LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-}" \
        OPENSKY_REFERENCE="$reference" \
        FONTCONFIG_FILE="${FONTCONFIG_FILE:-/etc/fonts/fonts.conf}" \
        bash "$0" --isolated "$(realpath "${1:-target/debug/mage}")"
fi
[[ -z ${DISPLAY:-} && -z ${WAYLAND_DISPLAY:-} && -z ${HOME:-} ]]
mount -t tmpfs -o mode=1777 tmpfs /tmp/.X11-unix
ip link set lo up
umask 077
export BIN=$2
test -x "$BIN"
root=$(mktemp -d /tmp/mage-form.XXXXXXXX)
export HOME="$root" XDG_RUNTIME_DIR="$root/run" MAGE_CONFIG_DIR="$root/config" MAGE_DATA_DIR="$root/data"
mkdir "$XDG_RUNTIME_DIR" "$MAGE_CONFIG_DIR" "$MAGE_DATA_DIR"
printf '[desktop]\nenabled = true\nbackend = "assist"\n' >"$MAGE_CONFIG_DIR/config.toml"
registry=(/nix/store/*-at-spi2-core-*/libexec/at-spi2-registryd)
gtk=(/nix/store/*-gtk+3-*/lib/libgtk-3.so.0)
xd=(/nix/store/*-xdotool-*/bin/xdotool)
export REGISTRY=${registry[0]} GTK=${gtk[0]} XD=${xd[0]}
export HANDOFF
HANDOFF="$(dirname "$(realpath "$0")")/assist-handoff.bash"
test -x "$REGISTRY" && test -r "$GTK" && test -x "$XD" || exit 1
export XDG_DATA_DIRS=${REGISTRY%/libexec/*}/share XDG_SESSION_TYPE=x11 GDK_BACKEND=x11 GTK_A11Y=always
cd "$root"
if [[ -n $OPENSKY_REFERENCE ]]; then
    [[ $(git -C "$OPENSKY_REFERENCE" rev-parse HEAD) == dc0c17b3a07a682ae73b0eb2f984e7d8d613e21b ]]
    node <<'JS'
const { workflow } = require(process.env.OPENSKY_REFERENCE + '/app/workflows.js');
workflow('save workflow imported-form ["press tab","type {{body}}"]', { directory: process.cwd() })
  .then(() => require('node:assert/strict').rejects(
    workflow('save workflow crossing ["switch window ReviewDestination","type {{body}}","switch window IsolatedForm"]', { directory: process.cwd() }),
    /Unknown workflow step/))
  .catch(error => { console.error(error); process.exitCode = 1; });
JS
    test -s workflows.json
fi
Xvfb -displayfd 3 -screen 0 1344x880x24 -nolisten tcp 3>display >xvfb.log 2>&1 &
server=$!
trap 'kill "$server" 2>/dev/null || :; wait "$server" || :' EXIT
for _ in {1..100}; do [[ -s display ]] && break; kill -0 "$server"; sleep .05; done
read -r n <display
[[ $n =~ ^[0-9]+$ ]]
export DISPLAY=":$n"
dbus-run-session -- bash -eu <<'BUS'
gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus --method org.a11y.Bus.GetAddress
"$REGISTRY" &
registry=$!
python3 - <<'PY' &
import ctypes as c
import os
from pathlib import Path

g = c.CDLL(os.environ['GTK'])
g.gtk_init(None, None)
g.gtk_window_new.restype = g.gtk_entry_new.restype = g.gtk_box_new.restype = c.c_void_p
window = c.c_void_p(g.gtk_window_new(0))
g.gtk_window_set_title(window, b'IsolatedForm')
g.gtk_window_set_default_size(window, 1344, 880)
box = c.c_void_p(g.gtk_box_new(1, 0))
g.gtk_container_add(window, box)
first, second = [c.c_void_p(g.gtk_entry_new()) for _ in range(2)]
g.gtk_widget_get_accessible.restype = c.c_void_p
for entry, name in [(first, b'First field'), (second, b'Second field')]:
    g.atk_object_set_name(c.c_void_p(g.gtk_widget_get_accessible(entry)), name)
g.gtk_container_add(box, first)
g.gtk_container_add(box, second)
g.gtk_entry_set_text(first, b'X')
g.gtk_settings_get_default.restype = c.c_void_p
g.g_object_set(c.c_void_p(g.gtk_settings_get_default()), b'gtk-cursor-blink', 0, None)
g.gtk_widget_show_all(window)
g.gtk_widget_grab_focus(first)
destination = c.c_void_p(g.gtk_window_new(0))
g.gtk_window_set_title(destination, b'ReviewDestination')
g.gtk_window_move(destination, 850, 400)
other = c.c_void_p(g.gtk_entry_new())
g.gtk_container_add(destination, other)
g.gtk_widget_show_all(destination)
g.gtk_widget_grab_focus(other)
g.gtk_entry_get_text.restype = c.c_char_p

@c.CFUNCTYPE(None, c.c_void_p, c.c_void_p)
def changed(widget, data):
    entry = c.c_void_p(widget)
    path = {first.value:'first', second.value:'second', other.value:'other'}[entry.value]
    Path(path).write_bytes(g.gtk_entry_get_text(entry))

for field in (first, second, other):
    g.g_signal_connect_data(field, b'changed', changed, None, None, 0)

@c.CFUNCTYPE(None, c.c_void_p, c.c_void_p)
def submit(widget, data):
    with open('submits', 'ab') as f:
        f.write(b'1')
    # The first Enter is deliberately ignored by the native application.
    if Path('reveal').exists():
        g.gtk_button_new_with_label.restype = c.c_void_p
        button = c.c_void_p(g.gtk_button_new_with_label(b'Continue'))
        g.gtk_container_add(box, button)
        g.gtk_widget_show(button)

g.g_signal_connect_data(second, b'activate', submit, None, None, 0)
g.gtk_main()
PY
app=$!
trap 'kill "$app" "$registry" 2>/dev/null || :; wait || :' EXIT
timeout 8 "$XD" search --sync --onlyvisible --name IsolatedForm windowfocus
sleep 1
if [[ -n $OPENSKY_REFERENCE ]]; then
    python3 "${HANDOFF%/*}/assist-exits.py"
fi
python3 "${HANDOFF%/*}/assist-provider.py"
python3 - <<'PY'
import base64, http.server, json, os, pty, re, select, subprocess, threading, time
from pathlib import Path

binary = os.environ['BIN']

def run(text, reviews, failure=None, before_switch=None):
    pid, fd = pty.fork()
    if pid == 0:
        os.execv(binary, [binary, 'assist', '--slow', '--control', text])
    output = b''
    approved = 0
    deadline = time.monotonic() + 25
    try:
        while True:
            assert select.select([fd], [], [], max(0, deadline-time.monotonic()))[0], output
            try:
                chunk = os.read(fd, 4096)
            except OSError:
                break
            if not chunk:
                break
            output += chunk
            tokens = re.findall(b"Type '(yes [0-9a-f]+)' to approve", output)
            if len(tokens) > approved:
                assert approved < reviews, output
                if text.startswith('target paste'):
                    assert b'clipboard' in output, output
                if text.startswith('ask '):
                    assert b'Black rectangles' in output, output
                if before_switch and approved == 1:
                    assert b'XID' in output and b'PID' in output, output
                    before_switch()
                approved += 1
                os.write(fd, tokens[-1] + b'\n')
    finally:
        os.close(fd)
        status = os.waitpid(pid, 0)[1]
    if failure:
        assert os.waitstatus_to_exitcode(status) == 1 and failure in output, output
    else:
        assert status == 0, output
    assert approved == reviews, output

run('save workflow crossing ["switch window ReviewDestination","type {{body}}","switch window IsolatedForm"]', 0)
def xd(*args):
    return subprocess.check_output([os.environ['XD'], *args]).strip()
dest = xd('search', '--name', '^ReviewDestination$')
source = xd('search', '--name', '^IsolatedForm$')
assert xd('getwindowfocus') == source
def hide_destination():
    xd('windowunmap', dest)
crossing = 'target run workflow crossing with transferred'
run(crossing, 2, b'window', hide_destination)
assert xd('getwindowfocus') == source and not Path('other').exists()
xd('windowmap', '--sync', dest)
def move_destination():
    xd('windowmove', '--sync', dest, '750', '320')
run(crossing, 2, b'changed', move_destination)
assert xd('getwindowfocus') == source and not Path('other').exists()
run(crossing, 4)
assert xd('getwindowfocus') == source and Path('other').read_text() == 'transferred'
assert not Path('first').exists() and not Path('second').exists()
print('PASS: changed window refused, exact destination reviewed, typed and returned', flush=True)
run('save workflow form ["press tab","wait"]', 0)
run('edit workflow form {"op":"replace","index":2,"step":"type {{body}}"}', 0)
steps = subprocess.check_output([binary, 'assist', 'inspect workflow form'])
assert b'body' in steps and b'2.' in steps, steps
if os.environ.get('OPENSKY_REFERENCE'):
    source = Path('workflows.json').read_bytes()
    definitions = json.loads(source)
    assert definitions == {'imported-form': ['press tab', 'type {{body}}']}
    request = 'import workflows ' + json.dumps(definitions)
    run(request, 0)
    store = Path(os.environ['MAGE_DATA_DIR'])/'assist/workflows.json'
    original = store.read_bytes()
    run(request, 0, b'exists')
    assert store.read_bytes() == original
    run('target run workflow imported-form with hello', 3)
    assert store.read_bytes() == original and b'hello' not in original
    assert Path('workflows.json').read_bytes() == source
    print('PASS: upstream workflow file imported, duplicate refused and replayed without persisting inputs')
else:
    run('target run workflow form with hello', 3)
assert not Path('first').exists() and Path('second').read_bytes() == b'hello'
print('PASS: workflow traversed to the second field')
run('target paste -日本', 1)
assert Path('second').read_text() == 'hello-日本'
print('PASS: reviewed Unicode paste')

requests = []
class Mock(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        requests.append(json.loads(self.rfile.read(int(self.headers['Content-Length']))))
        self.send_response(200)
        self.end_headers()
        if len(requests) in (2, 3, 5, 6):
            if len(requests) <= 3:
                proposal = dict(actions=[dict(action='press', text='enter')], expect_new='Continue')
            else:
                name = 'Second field' if len(requests) == 5 else 'First field'
                proposal = dict(actions=[dict(action='press', text='shift+tab')], expect_focus=name)
            call = dict(type='function', function=dict(name='propose_actions', arguments=json.dumps(proposal)))
            choice = dict(finish_reason='tool_calls', message=dict(role='assistant', tool_calls=[call]))
        else:
            choice = dict(finish_reason='stop', message=dict(role='assistant', content='ok'))
        self.wfile.write(json.dumps(dict(choices=[choice], usage=dict(completion_tokens=1, total_tokens=20))).encode())

server = http.server.HTTPServer(('127.0.0.1', 0), Mock)
os.environ['MAGE_ASSIST_ENDPOINT'] = f'http://127.0.0.1:{server.server_port}/v1'
os.environ['MAGE_ASSIST_MODEL'] = 'mock'
masks = dict(display=0, origin=[0, 0], size=[1344, 880], rectangles=[[0, 0, 672, 880]])
os.environ['MAGE_ASSIST_MASKS'] = json.dumps(masks)
threading.Thread(target=server.serve_forever, daemon=True).start()
run('ask Describe this fixture', 1)
url = requests[0]['messages'][-1]['content'][-1]['image_url']['url']
png = base64.b64decode(url.split(',', 1)[1], validate=True)
raw = subprocess.check_output(['ffmpeg', '-v', 'error', '-i', 'pipe:0', '-f', 'rawvideo',
                               '-pix_fmt', 'rgb24', 'pipe:1'], input=png)
assert len(raw) == 1344 * 880 * 3
for offset in range(0, len(raw), 1344 * 3):
    assert raw[offset:offset + 672 * 3] == bytes(672 * 3)
# The right half is outside the fixed mask. Both GTK entries span the form.
# Sample their interiors, then check the surrounding background was retained.
def pixel(x, y):
    offset = (y * 1344 + x) * 3
    return raw[offset:offset + 3]
assert pixel(900, 12) == pixel(900, 46) == bytes(3)
assert any(pixel(900, 180))
os.environ['MAGE_ASSIST_MASKS'] = json.dumps(dict(masks, size=[1280, 880]))
run('ask Test mismatch', 0, b'geometry')
assert len(requests) == 1
del os.environ['MAGE_ASSIST_MASKS']
run('auto Advance the form', 2, b'no visible change')
assert Path('submits').read_bytes() == b'1' and len(requests) == 2
Path('reveal').touch()
run('auto Advance the form', 3)
assert Path('submits').read_bytes() == b'11' and len(requests) == 4
assert 'expected control change was verified' in str(requests[-1])
print('PASS: ignored Enter was not retried; a real new GTK control allowed re-observation')
run('auto Focus the second field', 1, b'already has focus')
run('auto Focus the first field', 3)
assert len(requests) == 7 and 'expected control change was verified' in str(requests[-1])
run('target press tab', 1)
# GTK selects all text when focus returns via Tab. Restore the insertion point.
run('target press end', 1)
assert not Path('first').exists() and Path('second').read_text() == 'hello-日本'
print('PASS: refused unchanged focus; verified Shift+Tab to the named GTK field')
server.shutdown()
print('PASS: decoded uploaded PNG, fixed and accessible field masks, stale geometry refused')

# Stdin is data, never an approval source. A detached session has no controlling TTY.
for args, data, code in [([], b'help', 0), (['-'], b'', 2), (['--control', 'type secret'], b'yes\n', 2),
                         (['--control'], b'help\nstop\n', 2),
                         (['--lines'], b'x' * 65537 + b'\npause\n', 1), (['type secret'], b'', 1)]:
    result = subprocess.run([binary, 'assist', '--json', *args], input=data, capture_output=True,
                            start_new_session=True, timeout=5)
    assert result.returncode == code and b'secret' not in result.stdout, result
    events = [json.loads(line) for line in result.stdout.splitlines()]
    assert sum(e['type'] in ('done', 'error') for e in events) == 1, events
    assert events[-1].get('exit_code', 0) == code, events
assert not Path('data/assist/paused').exists()
assert Path('second').read_text() == 'hello-日本'
print('PASS: detached exit codes, terminal events, oversized line and piped approval refusal')

# Let the real approval expire. A timed-out request must release the lease and
# never send the effect, even if another client tried to acquire it mid-review.
pid, fd = pty.fork()
if pid == 0:
    os.execv(binary, [binary, 'assist', '--control', 'target type stale'])
output = b''
deadline = time.monotonic() + 45
started = None
try:
    while True:
        assert select.select([fd], [], [], max(0, deadline-time.monotonic()))[0], output
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            break
        if not chunk:
            break
        output += chunk
        if started is None and b'to approve within 30 seconds' in output:
            started = time.monotonic()
            busy = subprocess.run([binary, 'assist', '--json', 'inspect workflow form'],
                                  capture_output=True, timeout=4)
            assert busy.returncode == 1 and b'busy' in busy.stdout, busy
finally:
    os.close(fd)
    status = os.waitpid(pid, 0)[1]
assert started and time.monotonic() - started >= 29.9 and os.waitstatus_to_exitcode(status) == 1, output
assert Path('second').read_text() == 'hello-日本'
assert subprocess.check_output([binary, 'assist', 'inspect workflow form']) == steps
print('PASS: review timeout, exclusion and recovery without stale input')
PY
bash "$HANDOFF"
BUS
