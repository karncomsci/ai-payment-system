import type { NextConfig } from "next";

const apiOrigin = process.env.API_ORIGIN;

const config: NextConfig = {
  output: "standalone",
  async rewrites() {
    return apiOrigin
      ? [{ source: "/api/:path*", destination: new URL("/api/:path*", apiOrigin).href }]
      : [];
  },
};

export default config;
