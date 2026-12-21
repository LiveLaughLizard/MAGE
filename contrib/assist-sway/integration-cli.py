"""Exercise the actual terminal challenge only inside integration.sh's fixture."""
import os
import pty
import re
import socket
import sys

assert os.environ["WLR_BACKENDS"] == "headless"
assert os.environ["XDG_RUNTIME_DIR"] == os.path.join(os.path.dirname(os.environ["HOME"]), "portal")
assert os.path.samefile(os.environ["MAGE_SWAY_COMPOSITOR"], "build/sway/sway")

with socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET) as wrong_client:
    wrong_client.settimeout(2)
    wrong_client.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"] + ".mage"))
    assert wrong_client.recv(25) == b"\0"
    print("Rejected a same-UID client running the wrong executable.")

for success in (False, False, True):
    pid, fd = pty.fork()
    if not pid:
        os.execv(sys.argv[1], [sys.argv[1], "assist", "--control", "sway click"])
    output = b""
    answered = False
    while True:
        try:
            data = os.read(fd, 4096)
        except OSError:
            break
        if not data:
            break
        output += data
        challenge = re.search(rb"Type '(yes [a-f0-9]{6})' to approve", output)
        if challenge and not answered:
            assert b"Sway: Left click" in output, output
            os.write(fd, challenge[1] + b"\n")
            answered = True
    os.close(fd)
    _, status = os.waitpid(pid, 0)
    assert answered and (status == 0) == success, output
    expected = b"Sway dispatched" if success else b"Sway refused"
    assert expected in output, output
