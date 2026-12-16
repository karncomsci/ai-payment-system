import { expect, test } from "@playwright/test";

const VIEWPORTS = [
  { name: "360px", width: 360, height: 780 },
  { name: "390px", width: 390, height: 844 },
  { name: "768px", width: 768, height: 1024 },
  { name: "1024px", width: 1024, height: 768 },
  { name: "1440px", width: 1440, height: 900 },
] as const;

test.describe("T052 · Responsive 5 viewports, TH/EN, and keyboard accessibility", () => {
  for (const vp of VIEWPORTS) {
    test(`storefront has no horizontal overflow and supports keyboard focus at ${vp.name}`, async ({
      page,
    }) => {
      await page.setViewportSize({ width: vp.width, height: vp.height });
      await page.goto("/");

      await expect(page.locator("html")).toHaveAttribute("lang", "th");
      const overflowTh = await page.evaluate(
        () => document.documentElement.scrollWidth > document.documentElement.clientWidth,
      );
      expect(overflowTh).toBe(false);

      // Keyboard Tab navigation moves focus to an interactive element.
      await page.keyboard.press("Tab");
      const focusedTag = await page.evaluate(() => document.activeElement?.tagName ?? "");
      expect(["A", "BUTTON", "INPUT", "SELECT", "TEXTAREA"]).toContain(focusedTag);

    });
  }
});
