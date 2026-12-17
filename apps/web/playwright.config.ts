import { defineConfig, devices } from "@playwright/test";

// The mock stack is started with `docker compose up --wait` (Caddy serves HTTPS
// on https://localhost:3443 and proxies the Next.js app and Rust API).
const baseURL = process.env.E2E_BASE_URL ?? "https://localhost:3443";
const captureEvidence = process.env.E2E_CAPTURE_EVIDENCE === "true";

export default defineConfig({
  testDir: "../../tests/e2e",
  tsconfig: "./tsconfig.json",
  outputDir: "../../test-results/web",
  // Cases reset the single local mock stack between tests, so run them in order.
  workers: 1,
  use: {
    baseURL,
    ignoreHTTPSErrors: true,
    video: captureEvidence ? "on" : "off",
    screenshot: captureEvidence ? "on" : "off",
  },
  projects: [
    {
      name: "desktop",
      use: { ...devices["Desktop Chrome"], channel: process.env.PLAYWRIGHT_CHANNEL },
    },
    {
      name: "mobile",
      use: { ...devices["Pixel 7"], channel: process.env.PLAYWRIGHT_CHANNEL },
    },
  ],
});
