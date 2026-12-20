"""Exercise three native planner protocols on the disposable GTK display only."""
import http.server
import json
import os
from pathlib import Path
import pty
import re
import select
import stat
import subprocess
import threading
import time


assert Path.cwd() == Path(os.environ['HOME']) and str(Path.cwd()).startswith('/tmp/mage-form.')
binary = os.environ['BIN']
catalog = Path(__file__).resolve().parents[1] / 'src/assist/fixtures'
phrases = [s.split('|')[0] for s in (catalog/'opensky-shortcuts.txt').read_text().splitlines()
           if not s.startswith('#')]
for row in json.loads((catalog/'opensky-phrases.json').read_text()).values():
    for field in ('up', 'down', 'browser', 'calculator'):
        words = row[field]
        phrases.extend(words if isinstance(words, list) else [words])
assert len(phrases) == 444


def other(*args):
    return subprocess.run([binary, 'assist', *args], timeout=5, capture_output=True)


def exercise(protocol, route):
    requests = []

    class Mock(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            assert self.path == route
            requests.append(json.loads(self.rfile.read(int(self.headers['Content-Length']))))
            answer = 'reply' + str(len(requests))
            if protocol == 'gemini':
                content = dict(role='model', parts=[dict(text=answer)])
                reply = dict(candidates=[dict(finishReason='STOP', content=content)],
                             usageMetadata=dict(promptTokenCount=46, candidatesTokenCount=4, totalTokenCount=50))
            elif protocol == 'responses':
                message = dict(type='message', role='assistant', content=[dict(type='output_text', text=answer)])
                reply = dict(status='completed', output=[message], usage=dict(input_tokens=46, output_tokens=4, total_tokens=50))
            else:
                choice = dict(finish_reason='stop', message=dict(role='assistant', content=answer))
                reply = dict(choices=[choice], usage=dict(prompt_tokens=46, completion_tokens=4, total_tokens=50))
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.end_headers()
            self.wfile.write(json.dumps(reply).encode())

    server = http.server.HTTPServer(('127.0.0.1', 0), Mock)
    os.environ.update(MAGE_ASSIST_ENDPOINT='http://127.0.0.1:1/never', MAGE_ASSIST_MODEL='wrong',
                      MAGE_ASSIST_LAB_MODEL='wrong', MAGE_ASSIST_LAB_PROTOCOL=protocol,
                      MAGE_ASSIST_LAB_PRICES='{"mock":{"input":1,"output":1}}',
                      MAGE_ASSIST_LAB_ENDPOINT=f'http://127.0.0.1:{server.server_port}{route}')
    pid, fd = pty.fork()
    if pid == 0:
        os.execv(binary, [binary, 'assist', '--provider', 'lab', '--model', 'mock', '--json', '--control', '--lines'])
    threading.Thread(target=server.serve_forever, daemon=True).start()

    def send(text):
        os.write(fd, (text + '\n').encode())

    def expect(pattern):
        data = b''
        until = time.monotonic() + 10
        while not (match := re.search(pattern, data)):
            assert select.select([fd], [], [], max(0, until-time.monotonic()))[0], data[-800:]
            data += os.read(fd, 8192)
        return match[0]

    def challenge():
        return expect(b"Type 'yes [0-9a-f]+' to approve").split(b"'")[1].decode()

    try:
        send('ask first-question')
        first = challenge()
        assert not requests and other('displays').returncode == 1
        assert other('--complete', 'dis').returncode == 0
        send(first)
        expect(rb'reply1.*USD 0\.000050')
        for phrase in phrases:
            send('dry run ' + phrase)
            expect(b'Dry run only:')
        assert len(requests) == 1 and 'iVBORw0KGgo' in str(requests[0])
        send('follow text second-question')
        second = challenge()
        assert first != second
        send(second)
        expect(rb'reply2.*USD 0\.000100')
        assert all(t in str(requests[1]) for t in ('first-question', 'reply1', 'second-question'))
        send('help')
        expect(b'displays')
        send('displays')
        expect(b'bounds')
        assert other('--dry-run', 'scroll down').returncode == 0
        send('serve text lab')
        send(challenge())
        sock = Path(os.environ['MAGE_DATA_DIR'])/'assist/text-lab.sock'
        # bind(2) creates the name before the owner finishes setting its mode.
        # Never connect just because the name exists.
        deadline = time.monotonic() + 4
        while not (sock.is_socket() and stat.S_IMODE(sock.stat().st_mode) == 0o600):
            assert time.monotonic() < deadline
            time.sleep(.02)
        assert other('--follow', 'lab', 'invalid\nrequest').returncode != 0
        peer = subprocess.Popen([binary, 'assist', '--json', '--follow', 'lab', 'third-question'], stdout=subprocess.PIPE)
        token = challenge()
        assert len(requests) == 2
        send(token)
        answer = peer.communicate(timeout=8)[0]
        assert peer.returncode == 0 and b'reply3' in answer and b'USD 0.000150' in answer, answer
        assert 'third-question' in str(requests[2]) and 'reply1' in str(requests[2])
        for request in requests[1:]:
            assert 'iVBORw0KGgo' not in str(request) and 'tools' not in request
        victim = subprocess.Popen([binary, 'assist', '--follow', 'lab', 'cancelled-question'], stderr=subprocess.PIPE)
        challenge()
        assert other('stop').returncode == 0
        expect(b'request_failed')
        assert victim.wait(timeout=5) != 0 and not sock.exists() and len(requests) == 3
        assert other('displays').returncode == 0
        print('PASS:', protocol, '444 local previews, three priced turns, text-only continuation and Stop')
    finally:
        os.close(fd)
        os.waitpid(pid, 0)
        server.shutdown()
        server.server_close()


for name, path in [('chat', '/v1'), ('responses', '/v1/responses'), ('gemini', '/v1/models/mock:generateContent')]:
    exercise(name, path)
