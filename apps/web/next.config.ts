import type { NextConfig } from "next";

const config: NextConfig = {
  output: "standalone",
  env: {
    API_ORIGIN: process.env.API_ORIGIN ?? "http://api:8080",
  },
};

export default config;
