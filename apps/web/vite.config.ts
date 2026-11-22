import { readFileSync } from "node:fs";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

const pkg = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8")) as { version: string };

// In development the hosted API (solvor-web-api, port 8787) serves /api and /data.
export default defineConfig({
  plugins: [react()],
  define: { __APP_VERSION__: JSON.stringify(pkg.version) },
  server: {
    port: 5173,
    proxy: { "/api": "http://127.0.0.1:8787", "/data": "http://127.0.0.1:8787" },
  },
  build: { target: "es2023", chunkSizeWarningLimit: 2000 },
});
