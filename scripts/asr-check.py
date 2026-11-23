#!/usr/bin/env python3
"""Transcribes the synthetic mixes with a small Whisper model and counts whose words got into the text.
Runs inside the `elitemic-whisper` image (python:3.12-slim + faster-whisper):
  docker run --rm -v "$PWD":/work -v /tmp/whisper/models:/models elitemic-whisper \
      python /work/scripts/asr-check.py [--model base] LABEL=SUFFIX ...
SUFFIX is the file ending under out/dyn/, e.g. raw=.wav new=.v5.wav
"""
import argparse
import re
import wave

import numpy as np

from faster_whisper import WhisperModel

USER = [
    "Диспетчер, говорит борт двести сорок один, прошу разрешения на запуск двигателей.",
    "Понял вас, занимаю эшелон сто двадцать, курс триста пятьдесят.",
    "Выполняю четвёртый разворот, шасси выпущены, к посадке готов.",
]
NEIGHBOUR = [
    "Слушай, а ты вчера видел, какая погода была на аэродроме? Сплошной туман.",
    "Нет, я сначала проверяю топливо, потом давление, потом уже докладываю.",
    "Подожди, у меня тут опять всё зависло, сейчас перезапущу и попробую снова.",
]
MIXES = ["flat_n20", "flat_n25", "dyn_n20", "dyn_n25"]


def load_16k(path):
    """48 kHz mono 16-bit WAV -> 16 kHz float32 (windowed-sinc low-pass, then every third sample)."""
    with wave.open(path) as wav:
        assert wav.getframerate() == 48000 and wav.getsampwidth() == 2, path
        data = np.frombuffer(wav.readframes(wav.getnframes()), dtype=np.int16).reshape(-1, wav.getnchannels()).mean(axis=1) / 32768
    n = np.arange(-60, 61)
    taps = np.sinc(n / 3.2) / 3.2 * np.hamming(len(n))
    return np.convolve(data, taps / taps.sum(), "same")[::3].astype(np.float32)


def words(text):
    return re.findall(r"[а-я0-9]+", text.lower().replace("ё", "е"))


def stem(word):
    return word[:5]


def found(reference, heard):
    """Share of the reference's distinctive words (4+ letters) present in the transcript, by 5-letter stem."""
    keys = {stem(w) for s in reference for w in words(s) if len(w) >= 4}
    got = {stem(w) for w in heard}
    return len(keys & got), len(keys)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--model", default="base")
    parser.add_argument("--mixes", default=",".join(MIXES))
    parser.add_argument("variants", nargs="+")
    args = parser.parse_args()
    model = WhisperModel(args.model, device="cpu", compute_type="int8", download_root="/models")
    user_keys = {stem(w) for s in USER for w in words(s)}
    totals = {}
    for variant in args.variants:
        label, suffix = variant.split("=")
        for mix in args.mixes.split(","):
            segments, _ = model.transcribe(load_16k(f"/work/out/dyn/{mix}{suffix}"), language="ru", beam_size=5, vad_filter=False, condition_on_previous_text=False)
            text = " ".join(s.text.strip() for s in segments)
            heard = words(text)
            user = found(USER, heard)
            neighbour = found(NEIGHBOUR, [w for w in heard if stem(w) not in user_keys])
            total = totals.setdefault(label, [0, 0, 0, 0])
            for i, v in enumerate(user + neighbour):
                total[i] += v
            print(f"{label:6} {mix:9} own {user[0]:2}/{user[1]}  neighbour {neighbour[0]:2}/{neighbour[1]}  | {text}", flush=True)
    print()
    for label, (u, ut, n, nt) in totals.items():
        print(f"{label:6} own words kept {u}/{ut} ({100 * u / ut:.0f}%)   neighbour words in text {n}/{nt} ({100 * n / nt:.0f}%)")


if __name__ == "__main__":
    main()
