#!/usr/bin/env bash
# Check local Wav2Vec on a disposable PulseAudio monitor, not a microphone.
set -euo pipefail
if [[ ${1:-} == --retake ]]; then
    exec unshare -Urnm env -i PATH="$PATH" LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-}" \
        MAGE_TEST_RETAKE=1 bash "$0" --isolated "$(realpath "$2")"
fi
if [[ ${1:-} != --isolated ]]; then
    exec unshare -Urnm env -i PATH="$PATH" LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-}" \
        bash "$0" --isolated "$(realpath "$1")" "$(realpath "$2")" "$(realpath "$3")"
fi
[[ -z ${PULSE_SERVER:-} && -z ${HOME:-} ]]
umask 077
root=$(mktemp -d)
cd "$root"
export HOME="$root" MAGE_CONFIG_DIR="$root/config" MAGE_DATA_DIR="$root/data" XDG_RUNTIME_DIR="$root/run"
mkdir config data run
printf '[desktop]\nenabled=true\nbackend="assist"\n' >config/config.toml
pulse=(/nix/store/*-alsa-plugins-*/lib/alsa-lib/libasound_module_pcm_pulse.so)
export ALSA_PLUGIN_DIR=${pulse[0]%/*} ALSA_CONFIG_PATH="$root/alsa.conf"
printf 'pcm.!default { type pulse }\nctl.!default { type pulse }\n' >alsa.conf
export PULSE_SERVER="unix:$root/socket" PULSE_SINK=private PULSE_SOURCE=private.monitor PULSE_LATENCY_MSEC=150
pulseaudio -n --daemonize=no --exit-idle-time=-1 -L "module-native-protocol-unix socket=$root/socket auth-anonymous=1" \
    -L 'module-null-sink sink_name=private rate=48000' >pulse.log 2>&1 &
server=$!
trap 'kill "$server" 2>/dev/null || :; wait "$server" || :' EXIT
for _ in {1..100}; do [[ -S socket ]] && break; kill -0 "$server"; sleep .05; done
test -S socket
pacat --latency-msec=30 --playback </dev/zero >warm.log 2>&1 &
warm=$!
trap 'kill "$warm" "$server" 2>/dev/null || :; wait || :' EXIT
sleep 2
kill -0 "$warm"
if [[ ${MAGE_TEST_RETAKE:-} == 1 ]]; then
    "$2" private_microphone_retake --ignored --nocapture | rg '1 passed; 0 failed'
    ip link set lo up
    export MAGE_ASSIST_LIVE_PORT=18761
    "$2" actual_declined_voice_reviews --ignored --nocapture | rg '1 passed; 0 failed'
    timeout 25 "$2" private_live_retake --ignored --nocapture | rg '1 passed; 0 failed'
    exit 0
fi
export MAGE_ASSIST_WAV2VEC_MODEL=$3
export MAGE_ASSIST_WAV2VEC_SHA256=d1f15ab24750022d0793a2c6ee97f680386fe94e50056943d4d8a878f2dd851b
printf '%s  %s\n' "$MAGE_ASSIST_WAV2VEC_SHA256" "$3" | sha256sum --check
export MAGE_ASSIST_WAV2VEC_BYTES
MAGE_ASSIST_WAV2VEC_BYTES=$(stat -c %s "$3")
python3 - "$2" "$4" <<'PY'
import os,pty,re,select,subprocess,sys,time
binary,wav=sys.argv[1:]
pid,fd=pty.fork()
if pid==0:
    os.execv(binary,[binary,'assist','--control','transcribe 6'])
out=b''
player=None
deadline=time.monotonic()+55
try:
    while True:
        assert select.select([fd],[],[],max(0,deadline-time.monotonic()))[0],out
        try:
            data=os.read(fd,4096)
        except OSError:
            break
        if not data: break
        out+=data
        nonce=re.search(b"Type '(yes [0-9a-f]+)' to approve",out)
        if nonce and player is None:
            assert b'microphone' in out.lower()
            os.write(fd,nonce[1]+b'\n')
            while not subprocess.check_output(['pactl','list','short','source-outputs']):
                assert time.monotonic()<deadline, 'No microphone stream before timeout'
                time.sleep(.04)
            player=subprocess.Popen(['paplay',wav])
finally:
    os.close(fd)
    status=os.waitpid(pid,0)[1]
print(out.decode(errors='replace'))
assert status==0 and player and player.wait()==0
assert b'Voice draft (not executed)' in out and b'project' in out.lower()
PY
