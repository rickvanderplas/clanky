import { defineConfig } from "vite";

// Tauri expects a fixed port and reads the build from dist/.
export default defineConfig({
  clearScreen: false,
  publicDir: "assets",
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**", "**/crates/**", "**/target/**"] } },
  build: { target: "es2022", outDir: "dist", emptyOutDir: true },
});
