import type { NextConfig } from "next";

import { securityHeaders } from "./src/lib/security-headers";

const config: NextConfig = {
  output: "standalone",
  env: {
    API_ORIGIN: process.env.API_ORIGIN ?? "http://api:8080",
  },
  async headers() {
    return [
      {
        source: "/(.*)",
        headers: Object.entries(securityHeaders()).map(([key, value]) => ({
          key,
          value,
        })),
      },
    ];
  },
};

export default config;
