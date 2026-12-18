import { expect, test } from "@playwright/test";

test("shows the AI assistant settings cards, connection links and status dots", async ({ page }, info) => {
  const handle = process.env.ADMIN_E2E_HANDLE;
  const credential = process.env.ADMIN_E2E_CREDENTIAL;
  test.skip(!handle || !credential, "Requires an OWNER account provisioned on the isolated mock stack");

  await page.goto("/admin");
  await page.getByLabel("ชื่อบัญชี").fill(handle!);
  await page.getByLabel("รหัสผ่าน").fill(credential!);
  await page.getByRole("button", { name: "เข้าสู่ระบบ", exact: true }).click();

  const navigation = page.getByRole("navigation", { name: "เมนูจัดการร้าน" });
  await expect(navigation).toBeVisible({ timeout: 15_000 });
  await navigation.getByRole("button", { name: "ตั้งค่าผู้ช่วย AI" }).click();

  await expect(page.getByRole("radio", { name: "ใช้ Codex เป็นผู้ช่วยหลัก" })).toBeChecked();
  await expect(page.getByLabel("โมเดล Google Antigravity")).toBeVisible();
  const connect = page.getByRole("link", { name: "เชื่อมต่อ Google Antigravity" });
  await expect(connect).toHaveAttribute("href", "https://antigravity.google/");
  await expect(connect).toHaveAttribute("target", "_blank");
  await expect(page.getByTestId("provider-status-google_antigravity")).toHaveText("UNVERIFIED");
  await page.context().route("https://antigravity.google/**", (route) => route.fulfill({
    status: 200, contentType: "text/html", body: "<title>Antigravity</title>",
  }));
  const [loginPage] = await Promise.all([page.waitForEvent("popup"), connect.click()]);
  await loginPage.close();
  await expect(page.getByTestId("provider-status-google_antigravity")).toHaveText("กำลังเชื่อมต่อ");
  await expect(page.getByTestId("provider-dot-google_antigravity")).toHaveClass(/connecting/);
  const googleRadio = page.getByRole("radio", { name: "ใช้ Google Antigravity เป็นผู้ช่วยหลัก" });
  if (await googleRadio.isDisabled()) {
    await expect(page.getByTestId("provider-status-codex")).toHaveText("เชื่อมต่อแล้ว (บัญชี ChatGPT)");
    await expect(googleRadio).toBeDisabled();
    await expect(page.getByRole("radio", { name: "ใช้ Claude Code เป็นผู้ช่วยหลัก" })).toBeDisabled();
  } else {
    await expect(page.getByRole("radio", { name: "ใช้ Codex เป็นผู้ช่วยหลัก" })).toBeChecked();
    await googleRadio.check();
    await expect(page.getByRole("radio", { name: "ใช้ Codex เป็นผู้ช่วยหลัก" })).not.toBeChecked();
  }
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await page.evaluate(() => localStorage.removeItem("saidee:admin-assistant-connecting"));
  await page.screenshot({ path: info.outputPath("admin-assistant.png"), fullPage: true });
});
