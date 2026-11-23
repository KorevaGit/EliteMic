#!/usr/bin/env python3
"""Aligns a recording to the reference by 10 ms envelopes: align.py REFERENCE RECORDED OUT"""
import sys
import wave

import numpy as np


def load(path):
    with wave.open(path) as w:
        return np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(float) / 32768


def envelope(x):
    n = len(x) // 480
    return np.sqrt((x[: n * 480].reshape(n, 480) ** 2).mean(1))


ref, rec = load(sys.argv[1]), load(sys.argv[2])
a, b = envelope(ref), envelope(rec)
span = min(len(a), len(b) - 300)
shift = max(range(300), key=lambda k: float(np.dot(a[:span], b[k : k + span])))
out = np.zeros(len(ref))
part = rec[shift * 480 : shift * 480 + len(ref)]
out[: len(part)] = part
with wave.open(sys.argv[3], "wb") as w:
    w.setnchannels(1)
    w.setsampwidth(2)
    w.setframerate(48000)
    w.writeframes((np.clip(out, -1, 1) * 32767).astype(np.int16).tobytes())
print(f"shift {shift * 10} ms")
