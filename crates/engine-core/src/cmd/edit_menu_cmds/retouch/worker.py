"""LaMa inference subprocess. PhotoCraft owns document data and history."""

import importlib
import json
import math
from pathlib import Path
import struct
import sys
import traceback
import types

source = sys.stdin.buffer
output = sys.stdout.buffer
sys.stdout = sys.stderr
root = Path(sys.argv[1])
model = None
device = None


def load():
    global model, device, cv2, np, torch
    if model is not None:
        return
    import cv2
    import numpy as np
    import torch

    package = types.ModuleType("photocraft_lama_model")
    package.__path__ = [str(root / "model" / "code")]
    sys.modules[package.__name__] = package
    device = "cuda" if torch.cuda.is_available() else "cpu"
    loader = importlib.import_module(package.__name__ + ".lama")
    model = loader.load_lama_mpe(
        str(root / "model" / "weights" / "lama_large_512px.ckpt"),
        device, use_mpe=False, large_arch=True,
    )


def infer(rgb, mask):
    height, width = rgb.shape[:2]
    scale = min(1.0, 1536 / max(height, width))
    rw = max(64, math.ceil(width * scale / 64) * 64)
    rh = max(64, math.ceil(height * scale / 64) * 64)
    resized = cv2.resize(rgb, (rw, rh))
    binary = (cv2.resize(mask, (rw, rh)) >= 127).astype(np.float32)
    side = max(rh, rw)
    resized = cv2.copyMakeBorder(resized, 0, side - rh, 0, side - rw, cv2.BORDER_REFLECT)
    binary = cv2.copyMakeBorder(binary, 0, side - rh, 0, side - rw, cv2.BORDER_REFLECT)
    image = torch.from_numpy(resized.copy()).permute(2, 0, 1)[None].float().to(device) / 255
    selection = torch.from_numpy(binary.copy())[None, None].to(device)
    with torch.inference_mode():
        result = model(image * (1 - selection), selection)
    pixels = result[0].permute(1, 2, 0).float().cpu().numpy()[:rh, :rw]
    return cv2.resize(np.clip(np.round(pixels * 255), 0, 255).astype(np.uint8), (width, height)).tobytes()


def reply(pixels=b"", error=None):
    header = json.dumps(
        {"device": device, "error": error, "pixels": len(pixels)}, ensure_ascii=False
    ).encode()
    output.write(struct.pack("<I", len(header)))
    output.write(header)
    output.write(pixels)
    output.flush()


while line := source.readline():
    try:
        request = json.loads(line)
        if request["op"] == "load":
            load()
            reply()
            continue
        if request["op"] != "infer":
            raise ValueError("Unknown LaMa operation.")
        width, height = request["width"], request["height"]
        if min(width, height) < 1 or width * height > 32 * 1024 * 1024:
            raise ValueError("Invalid LaMa image dimensions.")
        length = width * height
        rgb = source.read(length * 3)
        mask = source.read(length)
        if len(rgb) != length * 3 or len(mask) != length:
            break
        load()
        image = np.frombuffer(rgb, np.uint8).reshape(height, width, 3)
        coverage = np.frombuffer(mask, np.uint8).reshape(height, width)
        reply(infer(image, coverage))
    except Exception as exc:
        traceback.print_exc()
        reply(error=str(exc)[:900])
