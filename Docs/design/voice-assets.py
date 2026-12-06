#!/usr/bin/env python3
"""Regenerate the 語音驗證 clips in assets/voice/ (the digits 0-9 in Mandarin
and English, and one of silence) with espeak-ng and opusenc.

Run from the repository root: `python3 Docs/design/voice-assets.py`. The same
tools give the same bytes (espeak-ng 1.52.0, opus-tools 0.2 with libopus
1.6.1; the Ogg serial is fixed), so a rerun that changes nothing leaves git
clean. Never feed it macOS `say`: Apple's voices may not be redistributed.
See assets/licenses/voice.md.
"""
import array
import hashlib
import pathlib
import shutil
import subprocess
import sys
import tempfile
import wave

ROOT = pathlib.Path(__file__).resolve().parents[2]
OUT = ROOT / "assets" / "voice"
# (folder, espeak-ng voice, the words for 0..9): the digits in the reader's
# language, 中文用普通話 (cmn), English with en.
VOICES = [
    ("zh", "cmn", "零一二三四五六七八九"),
    ("en", "en", "zero one two three four five six seven eight nine".split()),
]
SPEED = 140  # words per minute (espeak-ng's default is 175): slower, clearer
THRESHOLD = 400  # of 32767: quieter samples at either end are cut
PAD = 0.02  # seconds kept around the spoken part
OPUSENC = ["--quiet", "--bitrate", "24", "--framesize", "20", "--downmix-mono",
           "--padding", "0", "--serial", "1"]
SILENCE = 0.2  # seconds


def tool(name):
    path = shutil.which(name)
    if not path:
        sys.exit(f"{name} not found (brew install espeak-ng opus-tools)")
    return path


def trim(source, target):
    """Cut the quiet ends of an espeak-ng WAV (mono, 16-bit)."""
    with wave.open(str(source)) as w:
        rate, frames = w.getframerate(), w.readframes(w.getnframes())
        assert w.getnchannels() == 1 and w.getsampwidth() == 2
    samples = array.array("h", frames)
    loud = [i for i, s in enumerate(samples) if abs(s) > THRESHOLD]
    pad = int(rate * PAD)
    start, end = max(loud[0] - pad, 0), min(loud[-1] + pad, len(samples))
    with wave.open(str(target), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(samples[start:end].tobytes())
    return (end - start) / rate


def main():
    espeak, opusenc = tool("espeak-ng"), tool("opusenc")
    version = subprocess.run([espeak, "--version"], capture_output=True, text=True).stdout
    print(version.strip())
    rows = []
    with tempfile.TemporaryDirectory() as scratch:
        scratch = pathlib.Path(scratch)
        for folder, voice, words in VOICES:
            (OUT / folder).mkdir(parents=True, exist_ok=True)
            for digit, word in enumerate(words):
                spoken, cut = scratch / "spoken.wav", scratch / "cut.wav"
                subprocess.run([espeak, "-v", voice, "-s", str(SPEED), "-w", str(spoken), word],
                               check=True)
                seconds = trim(spoken, cut)
                target = OUT / folder / f"{digit}.opus"
                subprocess.run([opusenc, *OPUSENC, str(cut), str(target)], check=True)
                rows.append((target, seconds))
        quiet = scratch / "silence.wav"
        with wave.open(str(quiet), "wb") as w:
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(48000)
            w.writeframes(bytes(2 * int(48000 * SILENCE)))
        target = OUT / "silence.opus"
        subprocess.run([opusenc, *OPUSENC, str(quiet), str(target)], check=True)
        rows.append((target, SILENCE))
    for path, seconds in rows:
        data = path.read_bytes()
        print(f"{path.relative_to(ROOT)}\t{seconds:.2f} s\t{len(data)} B\t"
              f"{hashlib.sha256(data).hexdigest()[:16]}")


if __name__ == "__main__":
    main()
