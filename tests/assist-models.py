"""Prepare the optional trained fixtures from trusted local inputs, never from URLs."""

import hashlib
import pathlib
import subprocess
import sys

import onnx


root = pathlib.Path(sys.argv[1]).resolve(strict=True)


def check(name, expected):
    path = root / name
    with path.open('rb') as stream:
        if hashlib.file_digest(stream, 'sha256').hexdigest() != expected:
            raise ValueError(f'Unexpected digest for {name}')
    return path


# ONNX Model Zoo SqueezeNet opset 7. Dropout in inference mode is an
# identity; the old IR lists constant weights as external inputs too.
check('text-detection.onnx', 'a917b23dbd9524b465df7e922641b3ff2981623df4ded5a0234004ef2fee7cfe')
check('text-recognition.onnx', '86c145c2edb96c8caed5b1ebb8f44d706408922211451c309c625157dd6061c5')
check('speech-float.onnx', 'e46614273f03ff4b87923a965e417fa72004825522cb007c9c25633b8475490d')
model = onnx.load(check('squeeze.onnx', '1eeff551a67ae8d565ca33b572fc4b66e3ef357b0eb2863bb9ff47a918cc4088'))
layer, = [node for node in model.graph.node if node.op_type == 'Dropout']
if model.opset_import[0].version != 7 or len(layer.output) != 1 or len(layer.input) != 1:
    raise ValueError('Unexpected SqueezeNet graph')
layer.op_type = 'Identity'
del layer.attribute[:]
model.ir_version = 4
weights = {tensor.name for tensor in model.graph.initializer}
for node in list(model.graph.input):
    if node.name in weights:
        model.graph.input.remove(node)
onnx.checker.check_model(model)
output = root / 'inference.onnx'
if output.exists() or output.is_symlink():
    raise FileExistsError(output)
onnx.save(model, output)
for name in ['inference', 'text-detection', 'text-recognition', 'speech-float']:
    dest = root / f'{name}.rten'
    if dest.exists() or dest.is_symlink():
        raise FileExistsError(dest)
    subprocess.run(['rten-convert', f'{name}.onnx'], cwd=root, check=True)
(root / 'squeeze.rten').hardlink_to(root / 'inference.rten')
