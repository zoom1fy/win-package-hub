import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

// Vite + Vitest configuration for the win-package-hub desktop frontend.
// `tauri.conf.json` expects the dev server on http://localhost:1420 and the
// production bundle in `apps/desktop/dist`.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  envPrefix: ["VITE_", "TAURI_"],
  server: {
    // Bind IPv4 loopback explicitly: Vite/Node may otherwise listen on ::1 only
    // while WebView2 tries 127.0.0.1 for "localhost" (ERR_CONNECTION_REFUSED).
    host: "127.0.0.1",
    port: 1420,
    strictPort: true,
    watch: {
      // Rust sources are rebuilt by cargo, not by Vite.
      ignored: ["**/src-tauri/**"],
    },
  },
  build: {
    outDir: "dist",
    emptyOutDir: true,
    target: "es2022",
  },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test/setup.ts"],
    css: false,
    restoreMocks: true,
    clearMocks: true,
    include: ["src/**/*.test.{ts,tsx}"],
  },
});
