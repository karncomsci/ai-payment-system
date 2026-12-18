import { expect, test } from "@playwright/test";
import { openStorefront, postAssistantMessage } from "./storefront";

test("clearing chat keeps the cart and starts a fresh conversation", async ({ page }) => {
  await openStorefront(page);
  await page.getByTestId("variant-tee-black-m").getByTestId("add-to-cart").click();
  const cart = async () => (await page.request.get("/api/v1/cart")).json();
  await expect.poll(async () => (await cart()).items.length).toBe(1);
  const before = await cart();
  const message = "ค้นหา black tee";
  await postAssistantMessage(page, message);
  await expect(page.getByText(message, { exact: true }).first()).toBeVisible();
  page.once("dialog", dialog => dialog.dismiss());
  await page.getByTestId("chat-clear").click();
  await expect(page.getByText(message, { exact: true }).first()).toBeVisible();
  page.once("dialog", dialog => dialog.accept());
  const cleared = page.waitForResponse(r => r.request().method() === "DELETE" &&
    new URL(r.url()).pathname === "/api/v1/chat/messages");
  await page.getByTestId("chat-clear").click();
  expect(await (await cleared).json()).toEqual({ cleared: true });
  await expect(page.getByText(message, { exact: true })).toHaveCount(0);
  await page.reload();
  await expect(page.getByTestId("chat-input")).toBeEnabled();
  expect(await cart()).toEqual(before);
  expect(await (await page.request.get("/api/v1/chat/messages")).json()).toEqual([]);
  await page.getByTestId("chat-input").fill("confirm");
  await page.getByTestId("chat-send").click();
  await expect(page.getByText("confirm", { exact: true }).first()).toBeVisible();
});
