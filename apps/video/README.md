# Feature video

The Solvor GIS feature tour (about 4 minutes 50 seconds, 1920 × 1080, 30 fps): real footage of
the web app, a narration voiced with [Kokoro](https://github.com/hexgrad/kokoro) (open-source
text-to-speech, run locally), captions, chapters and title cards, composed with
[Remotion](https://www.remotion.dev).

| Step | Command | Output |
| --- | --- | --- |
| 1. Script | edit `script/scenes.json` (`say` is spoken, `caption` is shown) | |
| 2. Narration | `<tts venv>/python apps/video/scripts/tts.py` | `public/voice/*.wav`, `src/timing.json` |
| 3. Footage | `node apps/video/scripts/record.mjs [--only=scene,…]` | `public/clips/*.mp4`, `src/clips.json` |
| 4. Preview | `pnpm --filter @solvor/video run studio` | Remotion Studio in the browser |
| 5. Render | `pnpm --filter @solvor/video run render` | `out/solvor-gis-showcase.mp4` |
| 6. Chapters and captions | `node apps/video/scripts/chapters.mjs` | `out/chapters.txt`, `out/solvor-gis-showcase.vtt` |

Footage, narration audio and renders are not committed (they are rebuilt by the steps above).

## Setup

- **Narration:** a Python venv with `pip install kokoro-onnx==0.4.9 soundfile`, and the model files
  `kokoro-v1.0.onnx` and `voices-v1.0.bin` from the
  [kokoro-onnx releases](https://github.com/thewh1teagle/kokoro-onnx/releases/tag/model-files-v1.0)
  in `~/.solvor-build/tts/models`. The voice is `af_heart`. Words the voice mispronounces are
  spelled out in `say` ("G I S", "Geo Jason"); `caption` keeps the real spelling.
- **Footage:** the hosted API with the example data set on `http://127.0.0.1:8787` (see
  `docs/setup.md`, section 4) and Microsoft Edge. The recorder creates a throwaway account. It
  drives the app with a drawn cursor, records through the browser's screencast, caps still
  stretches at 1.4 seconds and speeds up waits for jobs and downloads.
- **Rendering:** Remotion downloads its headless Chrome on the first render and uses its own
  ffmpeg. The render script passes `--port 47123`, because Windows may reserve Remotion's
  default port range for Hyper-V.

## Licences

Remotion is free for individuals and companies of up to three people; larger companies need a
[Remotion company licence](https://www.remotion.dev/license) to render. Kokoro's model is
Apache-2.0. The fonts (Overpass, Overpass Mono) are SIL OFL 1.1. Map data in the footage is
© OpenStreetMap contributors and other sources named on screen.
