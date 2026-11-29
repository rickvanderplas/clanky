import { defineConfig } from "vite";

// Tauri verwacht een vaste poort en leest de build uit dist/.
export default defineConfig({
  clearScreen: false,
  publicDir: "assets",
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
  build: { target: "es2022", outDir: "dist", emptyOutDir: true },
  test: { environment: "node", include: ["tests/**/*.test.ts"] },
} as never);
