import { Composition } from "remotion";
import { SHOWCASE_FRAMES, Showcase } from "./Showcase";
import { FPS, HEIGHT, WIDTH } from "./timeline";

export function Root() {
  return <Composition id="Showcase" component={Showcase} durationInFrames={SHOWCASE_FRAMES} fps={FPS} width={WIDTH} height={HEIGHT} />;
}
