import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// In development the hosted API (solvor-web-api, port 8787) serves /api and /data.
export default defineConfig({
  plugins: [react()],
  server: {
    port: 5173,
    proxy: { "/api": "http://127.0.0.1:8787", "/data": "http://127.0.0.1:8787" },
  },
  build: { target: "es2023", chunkSizeWarningLimit: 2000 },
});
