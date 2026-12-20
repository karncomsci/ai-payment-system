import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { openStorefront } from "./storefront";

function repoRoot(): string {
  let dir = process.cwd();
  while (!existsSync(path.join(dir, "compose.yaml"))) {
    const parent = path.dirname(dir);
    if (parent === dir) throw new Error(`compose.yaml not found above ${process.cwd()}`);
    dir = parent;
  }
  return dir;
}

function resetMockStack() {
  execFileSync(
    process.execPath,
    [path.join(repoRoot(), "scripts", "reset-mock-stack.mjs")],
    { cwd: repoRoot(), encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
  );
}

async function addBlackTee(page: Page) {
  await page.getByTestId("catalog-search").fill("เสื้อดำ");
  const card = page.getByTestId("variant-tee-black-m");
  await expect(card).toBeVisible();
  await card.getByTestId("add-to-cart").click();
  await expect(page.getByTestId("cart-qty-tee-black-m")).toHaveText("1");
}

test.beforeEach(() => {
  resetMockStack();
});

test("mobile cart bar follows scroll and phone input accepts 10 digits formatted 0XX-XXX-XXXX", async ({
  page,
  isMobile,
}) => {
  await openStorefront(page);
  await addBlackTee(page);

  const bar = page.getByTestId("mobile-cart-bar");
  if (isMobile) {
    await expect(bar).toBeVisible();
    await expect(bar).toContainText("ตะกร้า");
    await expect(bar).toContainText("1");

    await bar.click();
    await expect(bar).toHaveCount(0);
    await expect(page.getByRole("heading", { name: "ตะกร้า" })).toBeInViewport();

    await page.evaluate(() => window.scrollTo(0, 0));
    await expect(bar).toBeVisible();
  } else {
    await expect(bar).toHaveCount(0);
  }

  const phone = page.getByTestId("address-phone");
  await phone.fill("081abc 234-5678");
  await expect(phone).toHaveValue("0812345678");
  await page.getByTestId("address-recipient").click();
  await expect(phone).toHaveValue("081-234-5678");

  await page.getByTestId("address-recipient").fill("สมชาย ใจดี");
  await page.getByTestId("address-line").fill("123 ถนนสุขุมวิท เขตวัฒนา");
  await page.getByTestId("address-postal-code").fill("10110");

  const addressRequest = page.waitForRequest((request) =>
    request.method() === "POST" && new URL(request.url()).pathname === "/api/v1/addresses");
  await page.getByTestId("save-address-and-quote").click();
  expect((await addressRequest).postDataJSON().phone).toBe("0812345678");
  await expect(page.getByTestId("quote-review")).toBeVisible();
});
