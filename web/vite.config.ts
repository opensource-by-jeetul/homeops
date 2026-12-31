import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// In development the API runs separately (`homeops serve` on :8080 by default).
const api = process.env.HOMEOPS_API ?? "http://127.0.0.1:8080";

export default defineConfig({
  plugins: [react()],
  server: { proxy: { "/api": api } },
  build: { outDir: "dist", sourcemap: false },
  test: { environment: "jsdom" },
});
