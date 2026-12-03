import type { CSSProperties, ReactNode } from "react";
import {
  AbsoluteFill,
  Audio,
  Easing,
  OffthreadVideo,
  Sequence,
  continueRender,
  delayRender,
  interpolate,
  spring,
  staticFile,
  useCurrentFrame,
  useVideoConfig,
} from "remotion";
import { useEffect, useState } from "react";
import { FPS, LEAD, SCENES, type Scene, TOTAL_FRAMES, captionCues } from "./timeline";

const C = {
  ink: "#0f171c",
  ink2: "#16232b",
  teal: "#0e6e73",
  ring: "#9be3dd",
  paper: "#eef1f3",
  muted: "#9fb2bb",
};
const SANS = "Overpass, 'Segoe UI', Arial, sans-serif";
const MONO = "'Overpass Mono', Consolas, monospace";

/** Load the brand fonts before the first frame is drawn. */
function useFonts() {
  const [handle] = useState(() => delayRender("fonts"));
  useEffect(() => {
    const faces = [
      new FontFace("Overpass", `url(${staticFile("fonts/overpass-variable.woff2")})`, { weight: "100 900" }),
      new FontFace("Overpass Mono", `url(${staticFile("fonts/overpass-mono-500.woff2")})`, { weight: "500" }),
    ];
    Promise.all(faces.map((f) => f.load().then((l) => document.fonts.add(l)))).finally(() => continueRender(handle));
  }, [handle]);
}

/** Concentric contour rings, the brand's mark, drawn as a slowly breathing field. */
function Contours({ opacity = 0.18, cx = 260, cy = 860, count = 12 }: { opacity?: number; cx?: number; cy?: number; count?: number }) {
  const f = useCurrentFrame();
  return (
    <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
      {Array.from({ length: count }, (_, i) => {
        const grow = interpolate(f, [0, 40 + i * 4], [0.6, 1], { extrapolateRight: "clamp", easing: Easing.out(Easing.cubic) });
        const drift = Math.sin((f + i * 17) / 55) * 6;
        return (
          <ellipse key={i} cx={cx + drift} cy={cy} rx={(140 + i * 120) * grow} ry={(96 + i * 86) * grow} fill="none"
            stroke={C.ring} strokeWidth={1.6} strokeOpacity={opacity * (1 - i / (count + 2))} />
        );
      })}
    </svg>
  );
}

function Mark({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 32 32">
      <circle cx="16" cy="16" r="15" fill={C.teal} />
      <g fill="none" stroke={C.ring} strokeWidth="1.6"><circle cx="16" cy="16" r="11" /><circle cx="16" cy="16" r="7" /><circle cx="16" cy="16" r="3" /></g>
    </svg>
  );
}

const rise = (f: number, at: number, fps: number) => spring({ frame: f - at, fps, config: { damping: 200 } });

/** Fade in from black and out to black at the scene's edges. */
function Dip({ frames, children }: { frames: number; children: ReactNode }) {
  const f = useCurrentFrame();
  const o = interpolate(f, [0, 10, frames - 10, frames], [0, 1, 1, 0], { extrapolateLeft: "clamp", extrapolateRight: "clamp" });
  return <AbsoluteFill style={{ opacity: o }}>{children}</AbsoluteFill>;
}

function Captions({ scene }: { scene: Scene }) {
  const f = useCurrentFrame();
  const t = f / FPS;
  const cue = captionCues(scene).find((c) => t >= c.from && t < c.to + 0.35);
  if (!cue) return null;
  const local = t - cue.from;
  const o = interpolate(local, [0, 0.25], [0, 1], { extrapolateRight: "clamp" });
  return (
    <div style={{ position: "absolute", left: 0, right: 0, bottom: 64, display: "flex", justifyContent: "center", opacity: o }}>
      <div style={{ maxWidth: 1380, background: "rgba(15,23,28,.86)", color: "#fff", fontFamily: SANS, fontSize: 38, lineHeight: 1.32,
        padding: "14px 28px", borderRadius: 12, textAlign: "center", fontWeight: 500 }}>
        {cue.text}
      </div>
    </div>
  );
}

/** Footage frame: 1600 × 900, centred horizontally, with room above it for the chapter title. */
const FRAME = { w: 1600, h: 900, top: 112 };

function Chapter({ scene }: { scene: Scene }) {
  const f = useCurrentFrame();
  const { fps } = useVideoConfig();
  const inP = rise(f, 4, fps);
  const style: CSSProperties = { position: "absolute", left: (1920 - FRAME.w) / 2, top: 30, height: 60, display: "flex", alignItems: "center",
    gap: 18, transform: `translateX(${(1 - inP) * -30}px)`, opacity: inP, fontFamily: SANS, color: "#fff" };
  return (
    <div style={style}>
      <div style={{ background: C.teal, fontFamily: MONO, fontSize: 30, padding: "4px 14px", borderRadius: 10 }}>{String(scene.number).padStart(2, "0")}</div>
      <div style={{ fontSize: 44, fontWeight: 780, letterSpacing: "-0.015em" }}>{scene.chapter}</div>
    </div>
  );
}

function Footage({ scene }: { scene: Scene }) {
  const f = useCurrentFrame();
  const { fps } = useVideoConfig();
  // A slow push-in; small enough that the app's edges (panel titles, toolbar) stay in the frame.
  const zoom = interpolate(f, [0, scene.frames], [1.0, 1.008]);
  const enter = rise(f, 0, fps);
  return (
    <AbsoluteFill style={{ background: `radial-gradient(1400px 900px at 50% 0%, ${C.ink2}, ${C.ink})` }}>
      <Contours opacity={0.09} cx={1760} cy={1020} count={9} />
      <div style={{ position: "absolute", left: (1920 - FRAME.w) / 2, top: FRAME.top, width: FRAME.w, height: FRAME.h, borderRadius: 18, overflow: "hidden",
        boxShadow: "0 30px 80px -20px rgba(0,0,0,.65), 0 0 0 1px rgba(255,255,255,.08)", transform: `scale(${0.97 + 0.03 * enter})` }}>
        <div style={{ width: "100%", height: "100%", transform: `scale(${zoom})`, transformOrigin: "50% 45%" }}>
          <OffthreadVideo src={staticFile(`clips/${scene.id}.mp4`)} muted style={{ width: "100%", height: "100%", objectFit: "cover" }} />
        </div>
      </div>
      <Chapter scene={scene} />
      <Captions scene={scene} />
    </AbsoluteFill>
  );
}

function TitleCard({ outro }: { outro: boolean }) {
  const f = useCurrentFrame();
  const { fps } = useVideoConfig();
  const a = rise(f, 6, fps), b = rise(f, 16, fps), c = rise(f, 30, fps), d = rise(f, 44, fps);
  const up = (p: number): CSSProperties => ({ opacity: p, transform: `translateY(${(1 - p) * 30}px)` });
  return (
    <AbsoluteFill style={{ background: `radial-gradient(1200px 800px at 75% 30%, ${C.ink2}, ${C.ink})`, fontFamily: SANS, color: "#fff" }}>
      <Contours opacity={0.22} />
      <div style={{ position: "absolute", left: 150, top: outro ? 250 : 300, width: 1500 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 26, ...up(a) }}>
          <div style={{ transform: `scale(${0.6 + 0.4 * a})` }}><Mark size={92} /></div>
          <div style={{ fontSize: 64, fontWeight: 800, letterSpacing: "-0.02em" }}>Solvor GIS</div>
        </div>
        <div style={{ fontSize: 104, fontWeight: 850, lineHeight: 1.0, letterSpacing: "-0.035em", marginTop: 46, ...up(b) }}>
          {outro ? "Free and open source." : "A GIS that keeps working"}
        </div>
        <div style={{ fontSize: 104, fontWeight: 850, lineHeight: 1.05, letterSpacing: "-0.035em", color: C.ring, ...up(c) }}>
          {outro ? "Windows, Linux and web." : "when the network doesn't."}
        </div>
        {outro ? (
          <div style={{ display: "flex", gap: 22, marginTop: 56, alignItems: "center", ...up(d) }}>
            <div style={{ background: C.teal, borderRadius: 14, padding: "22px 40px", fontSize: 44, fontWeight: 760 }}>gis.solvor.co.in</div>
            <div style={{ fontSize: 34, color: C.muted, fontFamily: MONO }}>MIT licence · v0.2.0</div>
          </div>
        ) : (
          <div style={{ fontSize: 38, color: C.muted, marginTop: 40, maxWidth: 1300, lineHeight: 1.35, ...up(d) }}>
            Maps, editing, analysis, satellite imagery, terrain, routing and print. Online anywhere, and fully offline.
          </div>
        )}
      </div>
    </AbsoluteFill>
  );
}

/** The progress line along the bottom, split into chapters. */
function Progress() {
  const f = useCurrentFrame();
  return (
    <div style={{ position: "absolute", left: 0, right: 0, bottom: 0, height: 8, display: "flex", gap: 3, background: "rgba(0,0,0,.25)" }}>
      {SCENES.map((s) => {
        const p = Math.min(1, Math.max(0, (f - s.from) / s.frames));
        return (
          <div key={s.id} style={{ flex: s.frames, background: "rgba(255,255,255,.18)", position: "relative" }}>
            <div style={{ position: "absolute", inset: 0, width: `${p * 100}%`, background: C.ring }} />
          </div>
        );
      })}
    </div>
  );
}

export function Showcase() {
  useFonts();
  return (
    <AbsoluteFill style={{ background: C.ink }}>
      {SCENES.map((s, i) => (
        <Sequence key={s.id} from={s.from} durationInFrames={s.frames} name={s.chapter}>
          <Dip frames={s.frames}>
            {s.kind === "title" ? <TitleCard outro={i > 0} /> : <Footage scene={s} />}
          </Dip>
          <Sequence from={Math.round(LEAD * FPS)} name={`voice ${s.id}`}>
            <Audio src={staticFile(`voice/${s.id}.wav`)} />
          </Sequence>
        </Sequence>
      ))}
      <Progress />
    </AbsoluteFill>
  );
}

export const SHOWCASE_FRAMES = TOTAL_FRAMES;
