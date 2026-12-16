import { expect, test } from "@playwright/test";

test("opens the Thai LOOM storefront", async ({ page }) => {
  await page.goto("/");
  await expect(page).toHaveTitle(/LOOM/);
  await expect(page.locator("html")).toHaveAttribute("lang", "th");
  await expect(
    page.getByRole("heading", { level: 1, name: "เลือกซื้อเสื้อผ้า" }),
  ).toBeVisible();
});
