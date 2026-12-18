import { expect, type Locator, type Page } from "@playwright/test";

export async function stripeField(page: Page, name: string, role: "textbox" | "button" = "textbox"): Promise<Locator> {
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

export async function submitCard(page: Page, number: string) {
  const email = await stripeField(page, "Email");
  await email.fill("checkout-test@example.com");
  await (await stripeField(page, "Card number")).fill(number);
  await (await stripeField(page, "Expiration date")).fill("1234");
  await (await stripeField(page, "Security code")).fill("123");
  const submit = await stripeField(page, "Pay", "button");
  await submit.click();
}
