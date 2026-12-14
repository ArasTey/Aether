import { defineConfig } from "vite";
import { resolve } from "node:path";

// Builds the real interface with the Tauri bridge replaced by demo/bridge.ts, so the layout
// can be reviewed in a browser. The shipped build uses vite.config.ts and the real bridge.
export default defineConfig({
  root: resolve(__dirname, ".."),
  resolve: {
    alias: {
      "@tauri-apps/api/core": resolve(__dirname, "bridge.ts"),
      "@tauri-apps/api/event": resolve(__dirname, "bridge.ts"),
    },
  },
  build: {
    outDir: resolve(__dirname, "../dist-demo"),
    emptyOutDir: true,
  },
});
