import { expect, test } from "@playwright/test";

test("signs in, opens the permitted admin tools, and revokes the session", async ({ page }, info) => {
  const handle = process.env.ADMIN_E2E_HANDLE;
  const credential = process.env.ADMIN_E2E_CREDENTIAL;
  test.skip(!handle || !credential, "Requires an OWNER account provisioned on the isolated mock stack");

  await page.goto("/admin");
  await expect(page.getByRole("heading", { name: "จัดการร้าน Saidee Store" })).toBeVisible();
  await page.getByLabel("ชื่อบัญชี").fill(handle!);
  await page.getByLabel("รหัสเข้าระบบ").fill(credential!);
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
  await expect(page.getByRole("combobox", { name: "ตัวหลัก", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "เชื่อมบัญชี Google Antigravity" })).toBeDisabled();
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await page.screenshot({ path: info.outputPath("admin-assistant.png"), fullPage: true });
  await navigation.getByRole("button", { name: "ประวัติการทำงาน" }).click();
  await expect(page.getByText(/admin\.login/).first()).toBeVisible();

  await page.getByRole("button", { name: "ออกจากระบบ" }).click();
  await expect(page.getByRole("button", { name: "เข้าสู่ระบบ", exact: true })).toBeVisible();
  expect((await page.request.get("/api/v1/admin/session")).status()).toBe(401);
});
