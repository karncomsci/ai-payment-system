import { expect, test } from "@playwright/test";

test("opens the Saidee Store storefront", async ({ page }) => {
  await page.goto("/");
  await expect(page).toHaveTitle("Saidee Store");
  await expect(page.getByRole("link", { name: "Saidee Store" })).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("lang", "th");
  await expect(
    page.getByRole("heading", { level: 1, name: "เลือกซื้อเสื้อผ้า" }),
  ).toBeVisible();
  await expect(page.locator('header nav a[href="#assistant"]')).toHaveCount(0);
  await expect(page.getByTestId("line-oa-panel")).toHaveCount(0);
  await expect(page.getByTestId("assistant-drawer")).toBeVisible();
  await page.getByTestId("chat-close").click();
  await expect(page.getByTestId("chat-toggle")).toBeVisible();
});
