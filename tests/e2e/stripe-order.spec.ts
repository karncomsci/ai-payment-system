import { expect, test, type Locator, type Page } from "@playwright/test";

async function stripeField(page: Page, name: string, role: "textbox" | "button" = "textbox"): Promise<Locator> {
  let field: Locator | undefined;
  await expect.poll(async () => {
    for (const frame of page.frames()) {
      const candidate = frame.getByRole(role, { name, exact: true }).first();
      if (await candidate.isVisible().catch(() => false)) {
        field = candidate;
        return true;
      }
    }
    return false;
  }, { timeout: 15_000 }).toBe(true);
  return field!;
}

async function reserveStripeOrder(page: Page) {
  await page.goto("/");
  const minimize = page.getByRole("button", { name: /ย่อหน้าต่างแชทผู้ช่วย AI|Minimize AI assistant/ });
  if (await minimize.isVisible()) await minimize.click();
  await page.getByTestId("catalog-search").fill("เสื้อดำ");
  const product = page.getByTestId("variant-tee-black-m");
  await expect(product).toBeVisible();
  const available = async () => {
    const products = await page.request.get("/api/v1/products");
    expect(products.ok()).toBe(true);
    const body = await products.json();
    return body.flatMap((item: { variants: Array<{ sku: string; available: number }> }) => item.variants)
      .find((variant: { sku: string }) => variant.sku.toLowerCase() === "tee-black-m").available as number;
  };
  const before = await available();
  await product.getByTestId("add-to-cart").click();
  await page.getByTestId("address-recipient").fill("Stripe Test");
  await page.getByTestId("address-phone").fill("0812345678");
  await page.getByTestId("address-line").fill("123 Test Road");
  await page.getByTestId("address-postal-code").fill("10110");
  await page.getByTestId("save-address-and-quote").click();
  await page.getByTestId("confirm-method-STRIPE").click();
  const id = (await page.getByTestId("order-id").textContent())!.trim();
  await page.getByRole("link", { name: /Stripe Checkout TEST/ }).click();
  return { id, before, available };
}

test("Stripe test checkout pays the committed order and consumes stock once", async ({ page, browser }) => {
  test.skip(process.env.STRIPE_ORDER_E2E !== "true", "Requires an isolated order stack and Stripe test credentials");
  test.setTimeout(90_000);
  const { id, before, available } = await reserveStripeOrder(page);
  await page.locator("section[aria-labelledby=stripe-test-heading] button").click();
  const email = await stripeField(page, "Email");
  await email.fill("checkout-test@example.com");
  await (await stripeField(page, "Card number")).fill("4242424242424242");
  await (await stripeField(page, "Expiration date")).fill("1234");
  await (await stripeField(page, "Security code")).fill("123");
  const submit = await stripeField(page, "Pay", "button");
  await submit.click();
  await expect(page).toHaveURL(/\/stripe-checkout\/return\?/);
  const order = async () => (await page.request.get(`/api/v1/orders/${id}`)).json();
  await expect.poll(async () => (await order()).status, { timeout: 25_000 }).toBe("PAID");
  await page.reload();
  await expect(page.getByRole("status")).toHaveText("ชำระเงินทดสอบสำเร็จ");
  expect((await order()).status).toBe("PAID");
  expect(await available()).toBe(before - 1);

  const otherShopper = await browser.newContext({ ignoreHTTPSErrors: true });
  try {
    const origin = new URL(page.url()).origin;
    const session = await otherShopper.request.post(`${origin}/api/v1/sessions`, {
      headers: { Origin: origin },
      data: { resume: true },
    });
    expect(session.ok()).toBe(true);
    const sessionId = new URL(page.url()).searchParams.get("session_id");
    expect(sessionId).toBeTruthy();
    const response = await otherShopper.request.get(
      `${origin}/api/v1/stripe/checkout-sessions/${encodeURIComponent(sessionId!)}`,
    );
    expect(response.status()).toBe(404);
  } finally {
    await otherShopper.close();
  }
});

test("Stripe-confirmed expiry releases stock and blocks reopening the old checkout", async ({ page }) => {
  test.skip(process.env.STRIPE_ORDER_E2E !== "true" || process.env.STRIPE_EXPIRY_E2E !== "true",
    "Requires explicit opt-in on an isolated order stack");
  test.setTimeout(90_000);
  const secret = process.env.STRIPE_SECRET_KEY;
  if (!secret || !/^sk_test_[A-Za-z0-9]+$/.test(secret)) {
    throw new Error("Stripe expiry E2E requires a Stripe test key");
  }

  const { id, before, available } = await reserveStripeOrder(page);
  expect(await available()).toBe(before - 1);
  const checkoutPath = `/api/v1/orders/${id}/stripe-checkout`;
  const opened = page.waitForResponse((response) => new URL(response.url()).pathname === checkoutPath);
  await page.getByRole("button", { name: "เปิดแบบฟอร์มทดสอบ" }).click();
  const checkout = await opened;
  expect(checkout.ok()).toBe(true);
  const { client_secret: clientSecret } = await checkout.json() as { client_secret: string };
  const [sessionId] = clientSecret.split("_secret_");
  if (!/^cs_test_[A-Za-z0-9_]+$/.test(sessionId)) throw new Error("Expected a Stripe test Session");

  const expired = await fetch(`https://api.stripe.com/v1/checkout/sessions/${sessionId}/expire`, {
    method: "POST",
    headers: { Authorization: `Bearer ${secret}`, "Stripe-Version": "2026-03-25.dahlia" },
    signal: AbortSignal.timeout(15_000),
  });
  expect(expired.ok).toBe(true);
  expect((await expired.json()).status).toBe("expired");
  await expect.poll(async () => (await (await page.request.get(`/api/v1/orders/${id}`)).json()).status,
    { timeout: 25_000 }).toBe("CANCELLED");
  expect(await available()).toBe(before);
  const reopened = await page.request.post(checkoutPath, {
    headers: {
      Origin: new URL(page.url()).origin,
      "X-CSRF-Token": checkout.request().headers()["x-csrf-token"],
    },
  });
  expect(reopened.status()).toBe(404);
});

test("changes a Stripe card order to PromptPay after retiring its original Session", async ({ page }) => {
  test.skip(process.env.STRIPE_ORDER_E2E !== "true" || process.env.STRIPE_SWITCH_E2E !== "true",
    "Requires explicit opt-in on an isolated Stripe test stack");
  test.setTimeout(120_000);
  const secret = process.env.STRIPE_SECRET_KEY;
  if (!secret || !/^sk_test_[A-Za-z0-9_]+$/.test(secret)) {
    throw new Error("Stripe method change E2E requires a Stripe test key");
  }
  const { id, before, available } = await reserveStripeOrder(page);
  const paymentPath = `/api/v1/orders/${id}/payment`;
  const checkoutPath = `/api/v1/orders/${id}/stripe-checkout`;
  async function openSession() {
    const response = page.waitForResponse((candidate) => new URL(candidate.url()).pathname === checkoutPath);
    await page.getByRole("button", { name: "เปิดแบบฟอร์มทดสอบ" }).click();
    const result = await response;
    expect(result.status()).toBe(200);
    const body: { client_secret: string } = await result.json();
    const [sessionId] = body.client_secret.split("_secret_");
    if (!/^cs_test_[A-Za-z0-9_]+$/.test(sessionId)) throw new Error("Expected a Stripe test Session");
    return sessionId;
  }
  async function lookupStripe(sessionId: string) {
    const response = await fetch(`https://api.stripe.com/v1/checkout/sessions/${sessionId}?expand%5B%5D=payment_intent`, {
      headers: { Authorization: `Bearer ${secret}`, "Stripe-Version": "2026-03-25.dahlia" },
      signal: AbortSignal.timeout(15_000),
    });
    expect(response.status).toBe(200);
    return response.json();
  }
  const firstSession = await openSession();
  const firstPayment = await (await page.request.get(paymentPath)).json();
  expect(firstPayment.method).toBe("STRIPE");
  expect((await lookupStripe(firstSession)).payment_method_types).toEqual(["card"]);

  await page.goto("/");
  await page.getByTestId("switch-method-button").click();
  await expect(page.getByTestId("method-change-method")).toHaveText("Stripe PromptPay");
  expect((await lookupStripe(firstSession)).status).toBe("expired");
  expect((await (await page.request.get(paymentPath)).json()).status).toBe("CANCELLED");
  await expect(page.getByTestId("order-id")).toHaveText(id);
  await page.getByTestId("confirm-change-method").click();
  await page.getByRole("link", { name: /Stripe Checkout TEST/ }).click();
  const secondSession = await openSession();
  expect(secondSession === firstSession).toBe(false);
  expect((await lookupStripe(secondSession)).payment_method_types).toEqual(["promptpay"]);
  const secondPayment = await (await page.request.get(paymentPath)).json();
  expect(secondPayment.order_id).toBe(id);
  expect(secondPayment.method).toBe("STRIPE_PROMPTPAY");
  expect(secondPayment.amount_minor).toBe(firstPayment.amount_minor);
  expect(secondPayment.expires_at).toBe(firstPayment.expires_at);
  expect(await available()).toBe(before - 1);

  if (process.env.STRIPE_PROMPTPAY_PAY_E2E === "true") {
    await (await stripeField(page, "Email")).fill("promptpay-test@example.com");
    await (await stripeField(page, "Pay", "button")).click();
    let testPaymentUrl: URL | undefined;
    await expect.poll(async () => {
      const checkout = await lookupStripe(secondSession);
      const intent = checkout.payment_intent;
      const value = intent?.next_action?.promptpay_display_qr_code?.data;
      if (intent?.livemode !== false || typeof value !== "string" || !URL.canParse(value)) return false;
      const url = new URL(value);
      if (url.protocol !== "https:" || !url.hostname.endsWith(".stripe.com")) return false;
      testPaymentUrl = url;
      return true;
    }, { timeout: 25_000 }).toBe(true);

    const simulator = await page.context().newPage();
    try {
      await simulator.goto(testPaymentUrl!.href);
      await simulator.getByRole("button", { name: /authorize|succeed payment/i }).click();
      await expect.poll(async () => (await (await page.request.get(`/api/v1/orders/${id}`)).json()).status,
        { timeout: 30_000 }).toBe("PAID");
      const paid = await (await page.request.get(paymentPath)).json();
      expect(paid.status).toBe("SUCCEEDED");
      expect(paid.amount_minor).toBe(firstPayment.amount_minor);
      expect(await available()).toBe(before - 1);
    } finally {
      await simulator.close();
    }
  }
});
