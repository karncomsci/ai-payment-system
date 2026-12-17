import type { Page } from "@playwright/test";

export async function minimizeAssistant(page: Page) {
  const button = page.getByTestId("chat-close");
  if (await button.isVisible()) {
    await button.click();
    await page.getByTestId("chat-toggle").waitFor();
  }
}

export async function openStorefront(page: Page, path = "/") {
  await page.goto(path);
  await page.getByTestId("variant-tee-black-m").waitFor();
  await minimizeAssistant(page);
}

export async function postAssistantMessage(page: Page, message: string) {
  await page.getByTestId("chat-toggle").click();
  await page.getByTestId("chat-input").fill(message);
  const sent = page.waitForResponse((response) =>
    new URL(response.url()).pathname === "/api/v1/chat/messages"
    && response.request().method() === "POST");
  await page.getByTestId("chat-send").click();
  const response = await sent;
  if (!response.ok()) throw new Error("The storefront rejected the assistant message");
}
