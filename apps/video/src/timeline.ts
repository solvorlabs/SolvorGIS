// The video's timeline, from the script (script/scenes.json), the narration lengths (timing.json,
// written by scripts/tts.py) and the footage lengths (clips.json, written by scripts/record.mjs).
// scripts/chapters.mjs repeats this arithmetic for the chapter list and captions file.
import clips from "./clips.json";
import script from "../script/scenes.json";
import timing from "./timing.json";

export const FPS = 30;
export const WIDTH = 1920;
export const HEIGHT = 1080;
/** Narration starts this long into each scene (seconds). */
export const LEAD = 0.5;
/** Picture after the narration ends (seconds); scripts/record.mjs uses the same tail. */
export const TAIL = 3.0;
/** Title cards (intro and outro) keep their picture a little longer. */
const TITLE_TAIL = 1.8;

export type Scene = {
  id: string;
  chapter: string;
  kind: "title" | "footage";
  say: string;
  caption: string;
  /** Chapter number for footage scenes (1-based). */
  number: number;
  from: number;
  frames: number;
  narration: number;
};

const clipLength = clips as Record<string, number>;
const narration = timing as Record<string, number>;

export const SCENES: Scene[] = (() => {
  let from = 0;
  let n = 0;
  return script.scenes.map((s) => {
    const kind = (s as { kind?: string }).kind === "title" ? "title" : "footage";
    const said = narration[s.id] ?? 6;
    const seconds = kind === "title" ? LEAD + said + TITLE_TAIL : Math.max(LEAD + said + TAIL, (clipLength[s.id] ?? 0) + 0.6);
    const frames = Math.ceil(seconds * FPS);
    const scene: Scene = { id: s.id, chapter: s.chapter, kind, say: s.say, caption: s.caption, number: kind === "footage" ? ++n : 0, from, frames, narration: said };
    from += frames;
    return scene;
  });
})();

export const TOTAL_FRAMES = SCENES.reduce((s, x) => s + x.frames, 0);

/** Split a caption into sentences and time each one by its share of the characters. */
export function captionCues(scene: Scene): { text: string; from: number; to: number }[] {
  const parts = scene.caption.match(/[^.!?]+[.!?]+(\s|$)|[^.!?]+$/g)?.map((p) => p.trim()).filter(Boolean) ?? [scene.caption];
  const total = parts.reduce((s, p) => s + p.length, 0);
  let t = LEAD;
  return parts.map((text) => {
    const len = (scene.narration * text.length) / total;
    const cue = { text, from: t, to: t + len };
    t += len;
    return cue;
  });
}
