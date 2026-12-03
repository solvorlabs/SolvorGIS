"""Narration for the feature video with Kokoro (open-source TTS, runs locally).

    <venv>/python apps/video/scripts/tts.py [--models DIR]

Reads apps/video/script/scenes.json and writes public/voice/<scene>.wav (24 kHz mono) plus
src/timing.json (each scene's narration length in seconds), which the Remotion composition uses
to time the scenes. Setup (once): a Python venv with `pip install kokoro-onnx==0.4.9 soundfile`,
and the model files kokoro-v1.0.onnx and voices-v1.0.bin from the kokoro-onnx releases in
~/.solvor-build/tts/models (or --models).
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import soundfile as sf
from kokoro_onnx import Kokoro

HERE = Path(__file__).resolve().parents[1]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--models", type=Path, default=Path.home() / ".solvor-build" / "tts" / "models")
    ap.add_argument("--only", nargs="*", help="scene ids to (re)generate")
    a = ap.parse_args()
    script = json.loads((HERE / "script" / "scenes.json").read_text(encoding="utf-8"))
    tts = Kokoro(str(a.models / "kokoro-v1.0.onnx"), str(a.models / "voices-v1.0.bin"))
    out = HERE / "public" / "voice"
    out.mkdir(parents=True, exist_ok=True)
    timing_file = HERE / "src" / "timing.json"
    timing = json.loads(timing_file.read_text(encoding="utf-8")) if timing_file.exists() else {}
    for s in script["scenes"]:
        if a.only and s["id"] not in a.only:
            continue
        samples, rate = tts.create(s["say"], voice=script["voice"], speed=script["speed"], lang="en-us")
        sf.write(out / f"{s['id']}.wav", samples, rate)
        timing[s["id"]] = round(len(samples) / rate, 3)
        print(f"{s['id']:10} {timing[s['id']]:6.2f} s", flush=True)
    timing_file.write_text(json.dumps(timing, indent=1) + "\n", encoding="utf-8")
    print(f"total narration {sum(timing.values()):.1f} s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
