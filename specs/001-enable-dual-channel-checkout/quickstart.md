# ตรวจรับเส้นทางซื้อและ Stripe

## ระบบจำลอง

1. เริ่มด้วย `docker compose up --build --wait` โดยใช้ `PAYMENT_MODE=mock` และ `PAYMENT_LIVE_ENABLED=false` เปิด `https://localhost:3443` และให้ระบบทดสอบใช้ฐานข้อมูลแยก
2. ค้นเสื้อดำไซซ์ M เพิ่มสองตัว ตรวจยอด 215 บาท และกดยืนยัน เลือก Payment Link หรือ PromptPay QR แยกคนละรอบ ตรวจป้าย TEST และยืนยันผลด้วยเครื่องมือทดสอบที่มีสิทธิ์ ตรวจ `PAID`, ยอดสต็อกที่ลดสองตัว และไม่ตัดซ้ำ
3. รัน `npm run test:e2e` จาก `apps/web` สำหรับเส้นทางซื้อบนเว็บ และ `cargo test --workspace` จาก `backend` ตรวจ quote หมดอายุ การกดซ้ำ เจ้าของผิดคน และการซื้อชิ้นสุดท้ายพร้อมกัน

## Stripe test form และ order integration

ตั้งค่า Price และ test keys ตาม [STRIPE_INTEGRATION_TODO.md](../../STRIPE_INTEGRATION_TODO.md) เปิด `/stripe-checkout` ทดสอบบัตรสำเร็จ บัตรถูกปฏิเสธ และตรวจหน้า return จากอีก browser session ตรวจว่า sandbox ไม่มี order หรือการตัดสต็อก

หลังผูกกับ order ให้ทดสอบ signed webhook, event ซ้ำ, ยอดผิด, สกุลเงินผิด, กลับจาก Stripe ขณะยัง unpaid, ผลล่าช้า และการกู้คืนโดย inquiry จดผลบัญชี Stripe test แยกจากผล mock

## ผู้ช่วย AI

หลัง Admin RBAC พร้อม ให้ทดสอบการตั้งค่าผ่าน deterministic mock ก่อน ตรวจว่า guest ถูกปฏิเสธ การเชื่อมที่หมดอายุใช้ต่อไม่ได้ การสลับบัญชีไม่เปลี่ยนตะกร้าหรือเจ้าของ session และตัวเลือกยังไม่ผ่านสิทธิ์ถูกปิดใช้งาน
