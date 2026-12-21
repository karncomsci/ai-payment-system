import type { NextConfig } from "next";

import { securityHeaders } from "./src/lib/security-headers";

const config: NextConfig = {
  output: "standalone",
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
