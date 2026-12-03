// Chapter list (YouTube description format) and WebVTT captions for the rendered video.
//   node apps/video/scripts/chapters.mjs
// Same arithmetic as src/timeline.ts. Writes out/chapters.txt and out/solvor-gis-showcase.vtt.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const VIDEO = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const read = (p) => JSON.parse(readFileSync(path.join(VIDEO, p), "utf8"));
const script = read("script/scenes.json");
const timing = read("src/timing.json");
const clips = read("src/clips.json");
const FPS = 30, LEAD = 0.5, TAIL = 3.0, TITLE_TAIL = 1.8;

let from = 0;
const scenes = script.scenes.map((s) => {
  const said = timing[s.id] ?? 6;
  const seconds = s.kind === "title" ? LEAD + said + TITLE_TAIL : Math.max(LEAD + said + TAIL, (clips[s.id] ?? 0) + 0.6);
  const frames = Math.ceil(seconds * FPS);
  const scene = { ...s, start: from / FPS, narration: said };
  from += frames;
  return scene;
});

const mmss = (t) => `${Math.floor(t / 60)}:${String(Math.floor(t % 60)).padStart(2, "0")}`;
const vtt = (t) => {
  const h = Math.floor(t / 3600), m = Math.floor((t % 3600) / 60), s = t % 60;
  return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}:${s.toFixed(3).padStart(6, "0")}`;
};

const chapters = scenes.filter((s, i) => i === 0 || s.kind !== "title" || i === scenes.length - 1)
  .map((s, i) => `${mmss(i === 0 ? 0 : s.start)} ${i === 0 ? "Introduction" : s.chapter}`);

const cues = [];
for (const s of scenes) {
  const parts = s.caption.match(/[^.!?]+[.!?]+(\s|$)|[^.!?]+$/g)?.map((p) => p.trim()).filter(Boolean) ?? [s.caption];
  const total = parts.reduce((n, p) => n + p.length, 0);
  let t = s.start + LEAD;
  for (const text of parts) {
    const len = (s.narration * text.length) / total;
    cues.push(`${vtt(t)} --> ${vtt(t + len)}\n${text}`);
    t += len;
  }
}

mkdirSync(path.join(VIDEO, "out"), { recursive: true });
writeFileSync(path.join(VIDEO, "out", "chapters.txt"), chapters.join("\n") + "\n");
writeFileSync(path.join(VIDEO, "out", "solvor-gis-showcase.vtt"), `WEBVTT\n\n${cues.join("\n\n")}\n`);
console.log(chapters.join("\n"));
console.log(`total ${mmss(from / FPS)} (${(from / FPS).toFixed(1)} s), ${cues.length} caption cues`);
