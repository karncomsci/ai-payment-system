import { expect, test } from "@playwright/test";

test("signs in, opens the permitted admin tools, and revokes the session", async ({ page }, info) => {
  const handle = process.env.ADMIN_E2E_HANDLE;
  const credential = process.env.ADMIN_E2E_CREDENTIAL;
  test.skip(!handle || !credential, "Requires an OWNER account provisioned on the isolated mock stack");

  await page.goto("/admin");
  await expect(page.getByRole("heading", { name: "จัดการร้าน Saidee Store" })).toBeVisible();
  await page.getByLabel("ชื่อบัญชี").fill(handle!);
  await page.getByLabel("รหัสผ่าน").fill(credential!);
  await page.getByRole("button", { name: "เข้าสู่ระบบ", exact: true }).click();

  const navigation = page.getByRole("navigation", { name: "เมนูจัดการร้าน" });
  await expect(navigation).toBeVisible();
  await navigation.getByRole("button", { name: "สินค้า สต็อก และราคา" }).click();
  await expect(page.getByLabel("จำนวนพร้อมขาย")).toBeVisible();
  await navigation.getByRole("button", { name: "คำสั่งซื้อและการกระทบยอด" }).click();
  await expect(page.getByRole("heading", { name: "คำสั่งซื้อและการกระทบยอด" })).toBeVisible();
  await navigation.getByRole("button", { name: "คิวส่งต่อพนักงาน" }).click();
  await expect(page.getByRole("heading", { name: "คิวส่งต่อพนักงาน" })).toBeVisible();
  await navigation.getByRole("button", { name: "ตั้งค่าผู้ช่วย AI" }).click();
  await expect(page.getByRole("radio", { name: "ใช้ Claude Code เป็นผู้ช่วยหลัก" })).toBeChecked();
  await expect(page.getByLabel("โมเดล Google Antigravity")).toBeVisible();
  const connect = page.getByRole("link", { name: "เชื่อมต่อ Google Antigravity" });
  await expect(connect).toHaveAttribute("href", "https://antigravity.google/");
  await expect(connect).toHaveAttribute("target", "_blank");
  await expect(page.getByTestId("provider-status-google_antigravity")).toHaveText("ยังไม่เชื่อมต่อ");
  await page.context().route("https://antigravity.google/**", (route) => route.fulfill({
    status: 200, contentType: "text/html", body: "<title>Antigravity</title>",
  }));
  const [loginPage] = await Promise.all([page.waitForEvent("popup"), connect.click()]);
  await loginPage.close();
  await expect(page.getByTestId("provider-status-google_antigravity")).toHaveText("กำลังเชื่อมต่อ");
  await expect(page.getByTestId("provider-dot-google_antigravity")).toHaveClass(/connecting/);
  await page.getByRole("radio", { name: "ใช้ Google Antigravity เป็นผู้ช่วยหลัก" }).check();
  await expect(page.getByRole("radio", { name: "ใช้ Claude Code เป็นผู้ช่วยหลัก" })).not.toBeChecked();
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await page.evaluate(() => localStorage.removeItem("saidee:admin-assistant-connecting"));
  await page.screenshot({ path: info.outputPath("admin-assistant.png"), fullPage: true });
  await navigation.getByRole("button", { name: "ประวัติการทำงาน" }).click();
  await expect(page.getByText(/admin\.login/).first()).toBeVisible();

  await page.getByRole("button", { name: "ออกจากระบบ" }).click();
  await expect(page.getByRole("button", { name: "เข้าสู่ระบบ", exact: true })).toBeVisible();
  expect((await page.request.get("/api/v1/admin/session")).status()).toBe(401);
});
