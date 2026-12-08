import { configDefaults, defineConfig } from "vitest/config"
import react from "@vitejs/plugin-react"

export default defineConfig({
  plugins: [react()],
  optimizeDeps: {
    include: ["@pierre/words/react", "@pierre/words/highlights", "@pierre/words/mermaid", "pele"],
  },
  server: {
    proxy: {
      "/api": "http://127.0.0.1:3001",
    },
  },
  test: {
    root: "../..",
    include: ["tests/web/**/*.test.{ts,tsx}"],
    // Paused MVP features: exclude components, hooks, utilities and shared lifecycle tests.
    exclude: [
      ...configDefaults.exclude,
      "tests/web/features/learning/sketchboard/**",
      "tests/web/features/learning/summary/**",
      "tests/web/features/learning/lifecycle.test.tsx",
    ],
    environment: "jsdom",
    environmentOptions: { jsdom: { url: "http://localhost/" } },
    setupFiles: "./tests/web/support/setup.ts",
  },
})
