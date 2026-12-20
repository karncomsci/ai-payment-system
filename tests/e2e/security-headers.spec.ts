import { expect, test } from "@playwright/test";

test("serves security headers on pages and proxied API responses", async ({ request }) => {
  for (const path of ["/", "/api/health/live"]) {
    const response = await request.get(path);
    expect(response.ok(), path).toBeTruthy();
    const headers = response.headers();
    expect(headers["content-security-policy"], path).toContain("default-src 'self'");
    expect(headers["content-security-policy"], path).toContain("frame-ancestors 'none'");
    expect(headers["content-security-policy"], path).toContain("script-src 'self' 'unsafe-inline' https://js.stripe.com");
    expect(headers["content-security-policy"], path).toContain("upgrade-insecure-requests");
    expect(headers["x-content-type-options"], path).toBe("nosniff");
    expect(headers["x-frame-options"], path).toBe("DENY");
    expect(headers["referrer-policy"], path).toBe("strict-origin-when-cross-origin");
    expect(headers["strict-transport-security"], path).toContain("max-age=31536000");
    expect(headers["permissions-policy"], path).toContain("camera=()");
  }
});
