import { submitCard } from "./stripe-fields";
import { expect, test } from "@playwright/test";

test("the return page can recheck a completed Stripe session that is still unpaid", async ({ page }) => {
  let paid = false;
  await page.route("**/api/v1/stripe/checkout-sessions/cs_test_delayed", (route) => route.fulfill({
    json: { status: "complete", payment_status: paid ? "paid" : "unpaid" },
  }));

  await page.goto("/stripe-checkout/return?session_id=cs_test_delayed");
  await expect(page.getByRole("status")).toHaveText("Stripe ยังไม่ยืนยันการชำระเงิน");

  paid = true;
  await page.getByRole("button", { name: "ตรวจสอบสถานะอีกครั้ง" }).click();
  await expect(page.getByRole("status")).toHaveText("ชำระเงินสำเร็จ");
});

test("the return page uses the API result when a Stripe session is inaccessible", async ({ page }) => {
  await page.route("**/api/v1/stripe/checkout-sessions/cs_test_other_owner", (route) =>
    route.fulfill({ status: 404, json: { code: "NOT_FOUND" } }));

  await page.goto("/stripe-checkout/return?session_id=cs_test_other_owner&payment_status=paid");
  await expect(page.getByRole("status")).toHaveText("ตรวจสอบสถานะรายการไม่ได้");
});

test("the Stripe return page waits for store settlement and shows orders under review", async ({ page }) => {
  let orderStatus = "PENDING_PAYMENT";
  await page.route("**/api/v1/stripe/checkout-sessions/cs_test_order", (route) => route.fulfill({
    json: {
      status: "complete",
      payment_status: "paid",
      order_id: "db2b1242-de82-4681-b23a-16ed842b0f7b",
      order_status: orderStatus,
    },
  }));
  await page.goto("/stripe-checkout/return?session_id=cs_test_order");
  await expect(page.getByRole("status")).toHaveText("Stripe รับชำระแล้ว ร้านกำลังตรวจสอบคำสั่งซื้อ");

  orderStatus = "REVIEW_REQUIRED";
  await page.getByRole("button", { name: "ตรวจสอบสถานะอีกครั้ง" }).click();
  await expect(page.getByRole("status")).toHaveText("คำสั่งซื้อนี้ต้องตรวจสอบเพิ่มเติม");

  orderStatus = "PAID";
  await page.getByRole("button", { name: "ตรวจสอบสถานะอีกครั้ง" }).click();
  await expect(page.getByRole("status")).toHaveText("ชำระเงินสำเร็จ");
});

test("Stripe test page mounts the configured form and reports the verified result", async ({ page }) => {
  await page.route("https://js.stripe.com/dahlia/stripe.js", (route) => route.fulfill({
    contentType: "application/javascript",
    body: `window.Stripe = (key) => ({
      initCheckoutFormSdk: ({ clientSecret, appearance }) => ({
        createForm: ({ layout }) => ({
          mount(selector) {
            const button = document.createElement('button');
            button.textContent = [key, layout, appearance.variables.colorPrimary].join(' ');
            button.onclick = () => this.confirm({ source: 'test-sdk' });
            document.querySelector(selector).append(button);
          },
          destroy() { document.querySelector('#checkout-form')?.replaceChildren(); },
          on(type, confirm) { this.confirm = confirm; },
        }),
        async loadActions() {
          if (await clientSecret !== 'cs_test_example_secret_abc') throw Error('missing session client secret');
          return { type: 'success', actions: { async confirm({ formConfirmEvent }) {
            if (formConfirmEvent.source !== 'test-sdk') throw Error('missing form event');
            location.href = '/stripe-checkout/return?session_id=cs_test_example';
            return { type: 'success' };
          } } };
        },
      }),
    });`,
  }));
  await page.route("**/api/v1/sessions", (route) => route.fulfill({ json: { csrf_token: "demo-csrf" } }));
  await page.route("**/api/v1/stripe/checkout-sessions", async (route) => {
    expect(route.request().method()).toBe("POST");
    expect(route.request().headers()["x-csrf-token"]).toBe("demo-csrf");
    await route.fulfill({ json: { client_secret: "cs_test_example_secret_abc", publishable_key: "pk_test_example" } });
  });
  await page.route("**/api/v1/stripe/checkout-sessions/cs_test_example", (route) =>
    route.fulfill({ json: { status: "complete", payment_status: "paid" } }));

  await page.goto("/stripe-checkout");
  await expect(page.locator('head script[src="https://js.stripe.com/dahlia/stripe.js"]')).toHaveCount(1);
  await page.getByRole("button", { name: "เปิดแบบฟอร์มชำระเงิน" }).click();
  await page.getByRole("button", { name: "pk_test_example expanded #0570de" }).click();
  await expect(page.getByRole("status")).toHaveText("ชำระเงินสำเร็จ");
});

test("Stripe Test Mode declines a card then confirms the demo Price in the iframe", async ({ page }) => {
  test.skip(process.env.STRIPE_FORM_E2E !== "true", "Requires an isolated HTTPS Stripe test stack");
  test.setTimeout(90_000);
  await page.goto("/stripe-checkout");
  await page.locator("section[aria-labelledby=stripe-test-heading] button").click();
  await expect(page.locator("#checkout-form iframe").first()).toBeVisible();
  await submitCard(page, "4000000000000002");
  await expect(page.getByRole("alert").filter({ hasText: "ยืนยันรายการไม่สำเร็จ" }))
    .toContainText("ยืนยันรายการไม่สำเร็จ", { timeout: 20_000 });
  await expect(page).toHaveURL(/\/stripe-checkout$/);
  await submitCard(page, "4242424242424242");
  await expect(page).toHaveURL(/\/stripe-checkout\/return\?/, { timeout: 20_000 });
  await expect(page.getByRole("status")).toHaveText("ชำระเงินสำเร็จ");
});
