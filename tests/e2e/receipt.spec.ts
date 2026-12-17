import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";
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

function runHelper(script: string, ...args: string[]): string {
  return execFileSync(
    process.execPath,
    [path.join(repoRoot(), "scripts", script), ...args],
    { cwd: repoRoot(), encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
  ).trim();
}

test.beforeEach(() => {
  runHelper("reset-mock-stack.mjs");
});

test.describe("US4 · Receipt PDF & Email (FR-011, FR-012, E23–E26, SC-006)", () => {
  test("shows receipt popup automatically on PAID, downloads PDF without email, validates & sends email, and dismisses", async ({
    page,
  }) => {
    await openStorefront(page);

    // Create order via Payment Link and settle to PAID.
    await page.getByTestId("catalog-search").fill("เสื้อดำ");
    const variantCard = page.getByTestId("variant-tee-black-m");
    await variantCard.getByTestId("add-to-cart").click();
    await expect(page.getByTestId("cart-qty-tee-black-m")).toHaveText("1");
    await page.getByTestId("cart-inc-tee-black-m").click();
    await expect(page.getByTestId("cart-qty-tee-black-m")).toHaveText("2");

    await page.getByTestId("address-recipient").fill("สมชาย ใบเสร็จ");
    await page.getByTestId("address-phone").fill("0812345678");
    await page.getByTestId("address-line").fill("99 ถนนสุขุมวิท เขตวัฒนา");
    await page.getByTestId("address-postal-code").fill("10110");
    await page.getByTestId("save-address-and-quote").click();
    await expect(page.getByTestId("quote-review")).toBeVisible();

    await page.getByTestId("confirm-method-LINK").click();
    await expect(page.getByTestId("order-id")).toBeVisible();
    const orderId = (await page.getByTestId("order-id").textContent())?.trim() ?? "";
    expect(orderId.length).toBeGreaterThan(0);

    // Wait for payment link to be created, then settle order to PAID.
    await expect(page.getByTestId("payment-checkout-link")).toBeVisible({ timeout: 15_000 });
    runHelper("mock-payment-outcome.mjs", orderId, "succeeded");
    await expect(page.getByTestId("order-status")).toContainText(/ชำระแล้ว|Paid/, {
      timeout: 15_000,
    });

    // Receipt popup must appear automatically on PAID (FR-011).
    const prompt = page.getByTestId("receipt-prompt");
    await expect(prompt).toBeVisible();

    // E23: Download PDF receipt without entering any email.
    const pdfHref = await page.getByTestId("print-receipt-button").getAttribute("href");
    expect(pdfHref).toBe(`/api/v1/orders/${orderId}/receipt`);
    const pdfResp = await page.request.get(pdfHref!);
    expect(pdfResp.status()).toBe(200);
    expect(pdfResp.headers()["content-type"]).toContain("application/pdf");
    const pdfBody = await pdfResp.body();
    expect(pdfBody.subarray(0, 8).toString("utf8")).toBe("%PDF-1.4");
    expect(pdfBody.toString("latin1")).toContain(orderId);

    // E24: Invalid email shows inline error and does not crash.
    await page.getByTestId("receipt-email-input").fill("not-an-email");
    await page.getByTestId("send-receipt-email-button").click();
    await expect(page.getByTestId("receipt-email-error")).toBeVisible();

    // Valid email sends successfully.
    await page.getByTestId("receipt-email-input").fill("buyer@example.com");
    await page.getByTestId("send-receipt-email-button").click();
    await expect(page.getByTestId("receipt-email-success")).toBeVisible();

    // Dismiss popup and confirm user can still reopen or print from the order card.
    await page.getByTestId("dismiss-receipt-prompt").click();
    await expect(prompt).toHaveCount(0);
    await expect(page.getByTestId("card-print-receipt")).toBeVisible();
  });
});
