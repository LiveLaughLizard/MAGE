"""A local MCP fixture returning an embedded image and a textured GLB."""
import base64
import json
import sys
from pathlib import Path

model = Path(__file__).with_name("gem.glb").read_bytes()
start = model.index(b"\x89PNG")
image = model[start:model.index(b"IEND", start) + 8]


def encode(data):
    return base64.b64encode(data).decode("ascii")


for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    if method == "initialize":
        result = {
            "protocolVersion": request["params"]["protocolVersion"],
            "serverInfo": {"name": "fixture", "version": "1"},
            "capabilities": {"tools": {}},
        }
    elif method == "tools/list":
        result = {"tools": [{"name": "gem", "description": "Display a gem.",
                             "inputSchema": {"type": "object", "properties": {}}}]}
    elif method == "tools/call":
        result = {"content": [
            {"type": "text", "text": "Created a gem."},
            {"type": "image", "mimeType": "image/png", "data": encode(image)},
            {"type": "resource", "resource": {
                "uri": "asset://gem.glb", "mimeType": "model/gltf-binary", "blob": encode(model)
            }},
        ]}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
