#!/usr/bin/env python3
"""Level report for the synthetic classroom mix: analyze.py INPUT.wav OUTPUT.wav [--delay SECONDS]"""
import argparse
import wave

import numpy as np

SEGMENTS = [("user only", 0, 6), ("neighbour only", 6, 12), ("both", 12, 18), ("neighbour only", 18, 24), ("user only", 24, 30)]


def load(path):
    with wave.open(path) as wav:
        assert wav.getsampwidth() == 2, f"{path}: expected 16-bit"
        data = np.frombuffer(wav.readframes(wav.getnframes()), dtype=np.int16).astype(np.float64) / 32768
        return data.reshape(-1, wav.getnchannels()).mean(axis=1), wav.getframerate()


def db(x):
    return 10 * np.log10(np.mean(x**2) + 1e-12)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("input")
    parser.add_argument("output")
    parser.add_argument("--delay", type=float, default=0.0, help="shift of the output relative to the input, seconds")
    args = parser.parse_args()
    source, rate = load(args.input)
    result, result_rate = load(args.output)
    assert rate == result_rate, "sample rates differ"
    shift = int(args.delay * rate)
    print(f"{'segment':<16}{'s':>8}{'in dBFS':>10}{'out dBFS':>10}{'change':>9}")
    for name, start, end in SEGMENTS:
        a = source[int((start + 0.3) * rate):int((end - 0.3) * rate)]
        b = result[int((start + 0.3) * rate) + shift:int((end - 0.3) * rate) + shift]
        if len(b) == 0:
            print(f"{name:<16}{start:>4}-{end:<3} output too short")
            continue
        print(f"{name:<16}{start:>4}-{end:<3}{db(a):>10.1f}{db(b):>10.1f}{db(b) - db(a):>+9.1f}")


if __name__ == "__main__":
    main()
