"""Compare CLI failures with real OpenSky inside assist-form.sh's isolated display."""
import fcntl
import json
import os
from pathlib import Path
import pty
import subprocess
import termios


assert Path.cwd() == Path(os.environ['HOME']) and str(Path.cwd()).startswith('/tmp/mage-form.')


def run(command, lines, **kwargs):
    result = subprocess.run(command + ['--json'], input='\n'.join(lines) + '\n',
                            text=True, capture_output=True, timeout=30, **kwargs)
    errors = [event for event in map(json.loads, result.stdout.splitlines())
              if event['type'] == 'error']
    assert len(errors) == len(lines), result
    return result.returncode, errors


upstream = ['node', os.path.join(os.environ['OPENSKY_REFERENCE'], 'bin/opensky-cli.js')]
mage = [os.environ['BIN'], 'assist', '--control', '--lines']


def controlled(lines):
    # Keep approvals separate from the command pipe. No review should be reached.
    master, slave = pty.openpty()

    def attach():
        os.setsid()
        fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

    try:
        return run(mage, lines, preexec_fn=attach, pass_fds=(slave,))
    finally:
        os.close(slave)
        os.close(master)


planner = 'ask describe this window'
numbered = 'click 99'
workflow = 'run workflow missing'
for lines, expected in [
    ([planner], [2]),
    ([numbered], [1]),
    ([workflow], [1]),
    ([planner, numbered], [2, 1]),
    ([workflow, planner], [1, 2]),
]:
    status, reference = run(upstream, lines)
    actual, errors = controlled(lines)
    assert actual == status == expected[-1], (lines, reference, errors, status, actual)
    assert [e['exit_code'] for e in errors] == expected, errors
    for event, code in zip(reference, expected):
        reason = 'No provider configured' if code == 2 else 'Workflows and numbered controls'
        assert reason in event['message'], event
