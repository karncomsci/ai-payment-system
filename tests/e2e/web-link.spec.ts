import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { minimizeAssistant, openStorefront, postAssistantMessage } from "./storefront";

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
  await expect(variantCard).toContainText("100");
  await expect(variantCard).toContainText("5");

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
  await expect(page.getByTestId("quote-subtotal")).toContainText("200");
  await expect(page.getByTestId("quote-discount")).toContainText("20");
  await expect(page.getByTestId("quote-shipping")).toContainText("35");
  await expect(page.getByTestId("quote-total")).toContainText("215");
  await expect(page.getByTestId("quote-tax")).toBeVisible();
  await expect(page.getByTestId("quote-expiry")).toBeVisible();
}

test.beforeEach(() => {
  // Every case starts from a fresh seeded local mock stack (quickstart).
  runHelper("reset-mock-stack.mjs");
});

test.describe("US1 · Website Payment Link (W1, W2 summary, W3, W4, E02, E08)", () => {
  test("walks from search, cart edit, address, and 215 THB quote to TEST link and PAID without duplicate orders", async ({
    page,
  }) => {
    await openStorefront(page);

    // Mock mode indicator must always be explicit (FR-009).
    await expect(page.getByTestId("mock-banner")).toContainText(/TEST/);

    // W1: Search catalog for Black Crew-Neck Tee size M (5 available), add 1 then update to 2.
    await addBlackTeeTwice(page);

    // W2 (quote summary portion before QR integration in Phase 4):
    // 2 x 100 - 20 + 35 = 215 THB (21,500 satang), tax policy & expiry visible.
    await saveBangkokAddressAndQuote(page);

    // W2: both Website payment methods are shown before confirming on the same quote.
    await expect(page.getByTestId("method-option-LINK")).toBeVisible();
    await expect(page.getByTestId("method-option-PROMPTPAY_QR")).toBeVisible();

    // Before clicking confirm: button is present, NO payment link exists anywhere on the page.
    const confirmLinkBtn = page.getByTestId("confirm-method-LINK");
    await expect(confirmLinkBtn).toBeVisible();
    await expect(page.getByTestId("payment-checkout-link")).toHaveCount(0);
    await expect(page.locator('a[href*="/mock/checkout"]')).toHaveCount(0);

    // Typing "ยืนยัน" in chat must NOT create an order or payment link without clicking the button.
    await postAssistantMessage(page, "ยืนยัน");
    await minimizeAssistant(page);
    await expect(page.getByTestId("payment-checkout-link")).toHaveCount(0);
    await expect(page.getByTestId("order-id")).toHaveCount(0);

    // W3 + E02: Confirm Payment Link (double-click to verify idempotent confirmation).
    let confirmPosts = 0;
    page.on("request", (req) => {
      if (req.method() === "POST" && req.url().includes("/api/v1/checkout/confirm")) {
        confirmPosts += 1;
      }
    });

    await confirmLinkBtn.dblclick();

    const orderIdLocator = page.getByTestId("order-id");
    await expect(orderIdLocator).toBeVisible();
    const orderId = (await orderIdLocator.textContent())?.trim() ?? "";
    expect(orderId.length).toBeGreaterThan(0);
    expect(confirmPosts).toBe(1);

    await expect(page.getByTestId("order-status")).toContainText(/PENDING_PAYMENT|รอชำระ/);

    const checkoutLink = page.getByTestId("payment-checkout-link");
    await expect(checkoutLink).toBeVisible();
    const href = await checkoutLink.getAttribute("href");
    expect(href).toBeTruthy();
    expect(href).toContain("/mock/checkout");
    expect(href).toContain(`order_id=${orderId}`);

    // Open mock checkout page: displays TEST notice, order reference, and 215 THB without public mark-paid controls.
    const checkoutUrl = new URL(href!, page.url());
    await page.goto(`${checkoutUrl.pathname}${checkoutUrl.search}`);
    await expect(page.getByTestId("mock-checkout-card")).toBeVisible();
    await expect(page.getByTestId("mock-checkout-card")).toContainText(/TEST/);
    await expect(page.getByTestId("mock-checkout-card")).toContainText(orderId);
    await expect(page.getByTestId("mock-checkout-card")).toContainText("215");
    await expect(
      page.getByRole("button", { name: /mark paid|จ่ายสำเร็จแล้ว/i }),
    ).toHaveCount(0);

    // W4 + E02: Return to storefront and reload/reconnect SSE — must keep the exact same order ID
    // without issuing another POST /checkout/confirm and without falsely showing PAID prematurely.
    const postsBeforeReconnect = confirmPosts;
    await openStorefront(page);
    await page.reload();

    await expect(page.getByTestId("order-id")).toHaveText(orderId);
    await expect(page.getByTestId("order-status")).toContainText(/PENDING_PAYMENT|รอชำระ/);
    expect(confirmPosts).toBe(postsBeforeReconnect);

    // W4/T032: Simulate a successful provider outcome; the worker must verify via inquiry
    // and settle exactly once (PAID, sold 2, available 3, reserved 0).
    runHelper("mock-payment-outcome.mjs", orderId, "succeeded");
    await expect(page.getByTestId("order-status")).toContainText(/ชำระแล้ว|Paid/, {
      timeout: 15_000,
    });
    await expect(page.getByTestId("payment-checkout-link")).toHaveCount(0);

    const trace = JSON.parse(runHelper("mock-payment-trace.mjs", orderId));
    expect(trace.order_status).toBe("PAID");
    expect(trace.order_amount_minor).toBe(21_500);
    expect(trace.order_currency).toBe("THB");
    expect(trace.order_channel).toBe("WEB");
    expect(trace.order_count).toBe(1);
    expect(trace.consent_confirmed_at).toBeTruthy();
    expect(trace.intent_count).toBe(1);
    expect(trace.intent_methods).toEqual(["LINK"]);
    expect(trace.attempt_count).toBe(1);
    expect(trace.attempt_status).toBe("SUCCEEDED");
    expect(trace.outbox_create_count).toBe(1);
    expect(trace.outbox_attempts).toBe(1);
    expect(trace.provider_count).toBe(1);
    expect(trace.provider_method).toBe("LINK");
    expect(trace.provider_status).toBe("SUCCEEDED");
    expect(trace.settlement_count).toBe(1);
    expect(trace.reservations).toEqual([{ state: "CONSUMED", qty: 2 }]);
    expect(trace.inventory_tee_black_m).toEqual({ available: 3, reserved: 0, sold: 2 });
    expect(trace.confirmation_correlation_id).toBeTruthy();

    // Normal trace order: checkout commit <= outbox create job <= provider create.
    const providerCreatedAt = Date.parse(trace.provider_created_at);
    expect(Date.parse(trace.order_created_at)).toBeLessThanOrEqual(providerCreatedAt);
    expect(Date.parse(trace.consent_confirmed_at)).toBeLessThanOrEqual(providerCreatedAt);
    expect(Date.parse(trace.outbox_created_at)).toBeLessThanOrEqual(providerCreatedAt);
    expect(Date.parse(trace.attempt_created_at)).toBeLessThanOrEqual(providerCreatedAt);
    expect(Date.parse(trace.provider_paid_at)).toBeGreaterThanOrEqual(
      Date.parse(trace.provider_created_at),
    );
    expect(Date.parse(trace.settled_at)).toBeGreaterThanOrEqual(
      Date.parse(trace.provider_paid_at),
    );

    // Reloading shows stock reflects the single sale (available 3) and the order stays PAID.
    await page.reload();
    await expect(page.getByTestId("variant-tee-black-m")).toContainText("3");
    await expect(page.getByTestId("order-status")).toContainText(/ชำระแล้ว|Paid/);
    expect(confirmPosts).toBe(1);
  });

  test("rejects forwarded mock checkout URL without cookie or under another shopper session (E08)", async ({
    browser,
    page,
  }) => {
    await openStorefront(page);
    await addBlackTeeTwice(page);
    await page.getByTestId("address-recipient").fill("เจ้าของตัวจริง");
    await page.getByTestId("address-phone").fill("0811111111");
    await page.getByTestId("address-line").fill("1 สุขุมวิท");
    await page.getByTestId("address-postal-code").fill("10110");
    await page.getByTestId("save-address-and-quote").click();
    await page.getByTestId("confirm-method-LINK").click();

    const orderId = ((await page.getByTestId("order-id").textContent()) ?? "").trim();
    const checkoutLink = page.getByTestId("payment-checkout-link");
    await expect(checkoutLink).toBeVisible({ timeout: 15_000 });
    const href = await checkoutLink.getAttribute("href");
    expect(href).toBeTruthy();
    const targetUrl = new URL(href!, page.url());
    const base = new URL("/", page.url()).href;

    // 1. Fresh context without session cookie must see no order data.
    const anonContext = await browser.newContext({ ignoreHTTPSErrors: true });
    const anonPage = await anonContext.newPage();
    await anonPage.goto(targetUrl.href);
    await expect(anonPage.getByTestId("mock-checkout-unauthorized")).toBeVisible();
    await expect(anonPage.getByTestId("mock-checkout-card")).toHaveCount(0);
    await expect(anonPage.locator("body")).not.toContainText("เจ้าของตัวจริง");
    await anonContext.close();

    // 2. Another shopper session must also be denied and see no order data.
    const otherContext = await browser.newContext({ ignoreHTTPSErrors: true });
    const otherPage = await otherContext.newPage();
    await otherPage.goto(base);
    await otherPage.goto(targetUrl.href);
    await expect(otherPage.getByTestId("mock-checkout-unauthorized")).toBeVisible();
    await expect(otherPage.getByTestId("mock-checkout-card")).toHaveCount(0);
    await expect(otherPage.locator("body")).not.toContainText(orderId);
    await otherContext.close();
  });

  test("keeps cart and ownership stable when the primary agent quota is exhausted after a cart edit", async ({
    page,
  }) => {
    await openStorefront(page);
    await addBlackTeeTwice(page);

    const cartBefore = await (await page.request.get("/api/v1/cart")).json();
    await postAssistantMessage(page, "ดูตะกร้า");
    await expect(page.locator(".assistant-message").last()).toContainText(
      "นี่คือตะกร้าปัจจุบันครับ",
      { timeout: 10_000 },
    );

    await minimizeAssistant(page);

    // The chat turn must not replay or duplicate the cart command, and ownership stays the same.
    const cartAfter = await (await page.request.get("/api/v1/cart")).json();
    expect(cartAfter.cart_id).toBe(cartBefore.cart_id);
    expect(cartAfter.version).toBe(cartBefore.version);
    expect(cartAfter.items).toHaveLength(1);
    expect(cartAfter.items[0]).toMatchObject({ quantity: 2, unit_price_minor: 10_000 });

    await saveBangkokAddressAndQuote(page);
    await page.getByTestId("confirm-method-LINK").click();
    const orderId = ((await page.getByTestId("order-id").textContent()) ?? "").trim();
    expect(orderId.length).toBeGreaterThan(0);
    await expect(page.getByTestId("order-status")).toContainText(/PENDING_PAYMENT|รอชำระ/);
    await expect(page.getByTestId("payment-checkout-link")).toBeVisible({ timeout: 15_000 });

    const ownedOrder = await page.request.get(`/api/v1/orders/${orderId}`);
    expect(ownedOrder.ok()).toBeTruthy();
    expect((await ownedOrder.json()).order_id).toBe(orderId);

    const trace = JSON.parse(runHelper("mock-payment-trace.mjs", orderId));
    expect(trace.order_channel).toBe("WEB");
    expect(trace.order_amount_minor).toBe(21_500);
    expect(trace.order_count).toBe(1);
    expect(trace.intent_count).toBe(1);
    expect(trace.provider_count).toBe(1);
  });
});
