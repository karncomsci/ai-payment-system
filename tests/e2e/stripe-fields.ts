import { expect, type Locator, type Page } from "@playwright/test";

export async function stripeField(page: Page, name: string | RegExp, role: "textbox" | "button" = "textbox"): Promise<Locator> {
  let field: Locator | undefined;
  await expect.poll(async () => {
    for (const frame of page.frames()) {
      const candidate = frame.getByRole(role, {
        name,
        exact: typeof name === "string",
      }).first();
      if (await candidate.isVisible().catch(() => false)) {
        field = candidate;
        return true;
      }
    }
    return false;
  }, { timeout: 15_000 }).toBe(true);
  return field!;
}

export async function submitCard(page: Page, number: string) {
  const email = await stripeField(page, "Email");
  await email.fill("checkout-test@example.com");
  // Stripe's Checkout form can show a payment-method selector before the card fields.
  for (const frame of page.frames()) {
    const cardNumber = frame.getByRole("textbox", { name: "Card number", exact: true }).first();
    if (await cardNumber.isVisible().catch(() => false)) break;
    const cardButton = frame.getByRole("button", { name: "Card", exact: true }).first();
    if (await cardButton.isVisible().catch(() => false)) {
      await cardButton.click().catch(() => {});
      break;
    }
  }
  await (await stripeField(page, "Card number")).fill(number);
  await (await stripeField(page, /Expiration/i)).fill("1234");
  await (await stripeField(page, "Security code")).fill("123");
  const submit = await stripeField(page, "Pay", "button");
  await submit.click();
}
