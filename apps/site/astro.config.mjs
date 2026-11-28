// gis.solvor.co.in: a static site (plain HTML, CSS and a little JS), deployed as files.
import { defineConfig } from "astro/config";

export default defineConfig({
  site: "https://gis.solvor.co.in",
  output: "static",
  trailingSlash: "always",
  build: { format: "directory" },
});
