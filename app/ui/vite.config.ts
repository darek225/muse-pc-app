import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Tauri serves the built frontend from ../dist relative to src-tauri;
// dev mode runs on a fixed port the desktop shell expects.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  build: { outDir: "dist", target: "es2021" },
});
