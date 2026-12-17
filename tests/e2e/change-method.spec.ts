import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page, type Request, type Route } from "@playwright/test";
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

async function addBlackTeeTwice(page: Page) {
  await page.getByTestId("catalog-search").fill("เสื้อดำ");
  const variantCard = page.getByTestId("variant-tee-black-m");
  await expect(variantCard).toBeVisible();
  await variantCard.getByTestId("add-to-cart").click();
  await expect(page.getByTestId("cart-qty-tee-black-m")).toHaveText("1");
  await page.getByTestId("cart-inc-tee-black-m").click();
  await expect(page.getByTestId("cart-qty-tee-black-m")).toHaveText("2");
}

async function saveBangkokAddressAndQuote(page: Page) {
  await page.getByTestId("address-recipient").fill("สมชาย ใจดี");
  await page.getByTestId("address-phone").fill("0812345678");
  await page.getByTestId("address-line").fill("123 ถนนสุขุมวิท เขตวัฒนา");
  await page.getByTestId("address-postal-code").fill("10110");
  await page.getByTestId("save-address-and-quote").click();
  await expect(page.getByTestId("quote-review")).toBeVisible();
}

async function clickInBothTabs(first: Page, second: Page, testId: string, path: string) {
  const context = first.context();
  const matches = (url: URL) => url.pathname === path;
  const isCommand = (request: Request) =>
    request.method() === "POST" && matches(new URL(request.url()));
  const barrier = Promise.withResolvers<void>();
  let requests = 0;
  const synchronize = async (route: Route) => {
    if (!isCommand(route.request())) return route.fallback();
    if (++requests === 2) barrier.resolve();
    await barrier.promise;
    await route.continue();
  };
  await context.route(matches, synchronize);
  try {
    await Promise.all([
      first.waitForResponse((response) => isCommand(response.request()), { timeout: 10_000 }),
      second.waitForResponse((response) => isCommand(response.request()), { timeout: 10_000 }),
      first.getByTestId(testId).click(),
      second.getByTestId(testId).click(),
    ]);
  } finally {
    barrier.resolve();
    await context.unroute(matches, synchronize);
  }
}

test.beforeEach(() => {
  runHelper("reset-mock-stack.mjs");
});

test.describe("US2 · Website method change (E17–E19, FR-006)", () => {
  test("switches LINK -> QR -> LINK on the same order and reservation, hides old artifacts, and dedupes two-tab confirm", async ({
    page,
    context,
  }) => {
    test.setTimeout(45_000);
    await openStorefront(page);
    await addBlackTeeTwice(page);
    await saveBangkokAddressAndQuote(page);

    // Start with Payment Link.
    await page.getByTestId("confirm-method-LINK").click();
    const orderId = ((await page.getByTestId("order-id").textContent()) ?? "").trim();
    expect(orderId.length).toBeGreaterThan(0);
    const link = page.getByTestId("payment-checkout-link");
    await expect(link).toBeVisible({ timeout: 15_000 });
    const originalHref = await link.getAttribute("href");
    expect(originalHref).toBeTruthy();

    let switchPosts = 0;
    let changeConfirmPosts = 0;
    page.on("request", (req) => {
      if (req.method() !== "POST") return;
      if (req.url().endsWith("/method-change")) switchPosts += 1;
      if (req.url().endsWith("/method-change/confirm")) changeConfirmPosts += 1;
    });

    // E17: request switch LINK -> PROMPTPAY_QR; old link is hidden immediately and no new
    // artifact appears until the new action is confirmed. Double click sends one command.
    await page.getByTestId("switch-method-button").dblclick();
    const confirmPanel = page.getByTestId("method-change-confirm");
    await expect(confirmPanel).toBeVisible({ timeout: 10_000 });
    expect(switchPosts).toBe(1);
    await expect(confirmPanel).toContainText("215");
    await expect(page.getByTestId("method-change-method")).toContainText("PromptPay QR");
    await expect(page.getByTestId("payment-checkout-link")).toHaveCount(0);
    await expect(page.getByTestId("promptpay-qr")).toHaveCount(0);

    const beforeConfirm = JSON.parse(runHelper("mock-payment-trace.mjs", orderId));
    expect(beforeConfirm.order_generation).toBe(1);
    expect(beforeConfirm.intent_count).toBe(1);
    expect(beforeConfirm.method_change_details).toHaveLength(1);
    expect(beforeConfirm.method_change_details[0].state).toBe("AWAITING_CONFIRMATION");
    expect(beforeConfirm.provider_details[0].status).toBe("CANCELLED");

    // E18: confirm the new QR method (double click sends one confirm request).
    await page.getByTestId("confirm-change-method").dblclick();
    await expect(page.getByTestId("promptpay-qr")).toBeVisible({ timeout: 15_000 });
    expect(changeConfirmPosts).toBe(1);
    await expect(page.getByTestId("order-id")).toHaveText(orderId);
    await expect(page.getByTestId("order-status")).toContainText(/PENDING_PAYMENT|รอชำระ/);
    await expect(page.getByTestId("payment-checkout-link")).toHaveCount(0);

    const afterQr = JSON.parse(runHelper("mock-payment-trace.mjs", orderId));
    expect(afterQr.order_generation).toBe(2);
    expect(afterQr.order_count).toBe(1);
    expect(afterQr.intent_count).toBe(2);
    expect(afterQr.intent_methods).toEqual(["LINK", "PROMPTPAY_QR"]);
    expect(afterQr.consent_count).toBe(2);
    expect(afterQr.attempt_count).toBe(2);
    expect(afterQr.active_attempt_count).toBe(1);
    expect(afterQr.outbox_create_count).toBe(2);
    expect(afterQr.provider_count).toBe(2);
    expect(afterQr.provider_method).toBe("PROMPTPAY_QR");
    expect(afterQr.provider_status).toBe("PENDING");
    expect(afterQr.method_change_count).toBe(1);
    expect(afterQr.attempt_details[0]).toMatchObject({ method: "LINK", status: "CANCELLED", artifact: null });
    expect(afterQr.attempt_details[1]).toMatchObject({ method: "PROMPTPAY_QR", status: "PENDING" });
    expect(afterQr.reservations).toEqual([{ state: "HELD", qty: 2 }]);

    // The old LINK artifact is no longer usable after cancellation.
    const oldUrl = new URL(originalHref!, page.url());
    await page.goto(`${oldUrl.pathname}${oldUrl.search}`);
    await expect(page.getByTestId("mock-checkout-unauthorized")).toBeVisible({ timeout: 10_000 });
    await expect(page.getByTestId("mock-checkout-card")).toHaveCount(0);

    // Return to the same order, then switch QR -> LINK while a second tab confirms the same change.
    await openStorefront(page, `/?order=${encodeURIComponent(orderId)}`);
    await expect(page.getByTestId("promptpay-qr")).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId("order-id")).toHaveText(orderId);

    const page2 = await context.newPage();
    let secondTabConfirmPosts = 0;
    page2.on("request", (req) => {
      if (req.method() !== "POST") return;
      if (req.url().endsWith("/method-change/confirm")) secondTabConfirmPosts += 1;
    });
    await openStorefront(page2, `/?order=${encodeURIComponent(orderId)}`);
    await expect(page2.getByTestId("promptpay-qr")).toBeVisible({ timeout: 15_000 });
    await expect(page2.getByTestId("switch-method-button")).toBeVisible();

    const changePath = `/api/v1/orders/${orderId}/method-change`;
    // Hold both requests until both clicks are sent, before either tab can see the update.
    await clickInBothTabs(page, page2, "switch-method-button", changePath);
    await expect(page.getByTestId("method-change-confirm")).toBeVisible({ timeout: 10_000 });
    await expect(page.getByTestId("method-change-method")).toContainText("Payment Link");
    await expect(page.getByTestId("promptpay-qr")).toHaveCount(0);
    await expect(page.getByTestId("payment-checkout-link")).toHaveCount(0);

    // The second tab receives its own confirmation action for the same generation.
    await expect(page2.getByTestId("method-change-confirm")).toBeVisible({ timeout: 10_000 });

    // Both tabs confirm concurrently; exactly one new intent/consent/attempt/outbox is created.
    await clickInBothTabs(page, page2, "confirm-change-method", `${changePath}/confirm`);
    await expect(page.getByTestId("payment-checkout-link")).toBeVisible({ timeout: 15_000 });
    await expect(page2.getByTestId("payment-checkout-link")).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId("order-id")).toHaveText(orderId);
    await expect(page2.getByTestId("order-id")).toHaveText(orderId);
    expect(changeConfirmPosts).toBe(2);
    expect(secondTabConfirmPosts).toBe(1);
    await expect(page.getByTestId("promptpay-qr")).toHaveCount(0);
    await expect(page2.getByTestId("promptpay-qr")).toHaveCount(0);

    const afterLink = JSON.parse(runHelper("mock-payment-trace.mjs", orderId));
    expect(afterLink.order_generation).toBe(3);
    expect(afterLink.order_count).toBe(1);
    expect(afterLink.intent_count).toBe(3);
    expect(afterLink.intent_methods).toEqual(["LINK", "LINK", "PROMPTPAY_QR"]);
    expect(afterLink.intent_details.map((i: { method: string }) => i.method))
      .toEqual(["LINK", "PROMPTPAY_QR", "LINK"]);
    expect(afterLink.consent_count).toBe(3);
    expect(afterLink.attempt_count).toBe(3);
    expect(afterLink.active_attempt_count).toBe(1);
    expect(afterLink.outbox_create_count).toBe(3);
    expect(afterLink.provider_count).toBe(3);
    expect(afterLink.provider_method).toBe("LINK");
    expect(afterLink.provider_status).toBe("PENDING");
    expect(afterLink.method_change_count).toBe(2);
    expect(afterLink.method_change_details.map((m: { state: string }) => m.state))
      .toEqual(["AWAITING_CONFIRMATION", "AWAITING_CONFIRMATION"]);
    expect(afterLink.attempt_details[0]).toMatchObject({ method: "LINK", status: "CANCELLED", artifact: null });
    expect(afterLink.attempt_details[1]).toMatchObject({ method: "PROMPTPAY_QR", status: "CANCELLED", artifact: null });
    expect(afterLink.attempt_details[2]).toMatchObject({ method: "LINK", status: "PENDING" });
    expect(afterLink.reservations).toEqual([{ state: "HELD", qty: 2 }]);
    expect(afterLink.confirmation_correlation_id).toBeTruthy();

    // Paying the final LINK settles once and consumes the original held reservation.
    runHelper("mock-payment-outcome.mjs", orderId, "succeeded");
    await expect(page.getByTestId("order-status")).toContainText(/ชำระแล้ว|Paid/i, { timeout: 15_000 });
    await expect(page2.getByTestId("order-status")).toContainText(/ชำระแล้ว|Paid/i, { timeout: 15_000 });
    await expect(page.getByTestId("payment-checkout-link")).toHaveCount(0);

    const settled = JSON.parse(runHelper("mock-payment-trace.mjs", orderId));
    expect(settled.order_status).toBe("PAID");
    expect(settled.order_generation).toBe(3);
    expect(settled.order_count).toBe(1);
    expect(settled.intent_count).toBe(3);
    expect(settled.provider_details[0].status).toBe("CANCELLED");
    expect(settled.provider_details[1].status).toBe("CANCELLED");
    expect(settled.provider_details[2].status).toBe("SUCCEEDED");
    expect(settled.settlement_count).toBe(1);
    expect(settled.reservations).toEqual([{ state: "CONSUMED", qty: 2 }]);
    expect(settled.inventory_tee_black_m).toEqual({ available: 3, reserved: 0, sold: 2 });
  });
});
