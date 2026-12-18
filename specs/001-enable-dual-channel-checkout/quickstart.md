# ตรวจรับเส้นทางซื้อและ Stripe

## ระบบจำลอง

1. เริ่มด้วย `docker compose up --build --wait` โดยใช้ `PAYMENT_MODE=mock` และ `PAYMENT_LIVE_ENABLED=false` เปิด `https://localhost:3443` และให้ระบบทดสอบใช้ฐานข้อมูลแยก (local stack ต้องเป็น HTTPS origin นี้ การตรวจ origin ของ Stripe/Mock และ Playwright จะปฏิเสธ HTTP)
2. ค้นเสื้อดำไซซ์ M เพิ่มสองตัว ตรวจยอด 215 บาท และกดยืนยัน เลือก Payment Link หรือ PromptPay QR แยกคนละรอบ ตรวจป้าย TEST และยืนยันผลด้วยเครื่องมือทดสอบที่มีสิทธิ์ ตรวจ `PAID`, ยอดสต็อกที่ลดสองตัว และไม่ตัดซ้ำ
3. รัน `npm run test:e2e` จาก `apps/web` สำหรับเส้นทางซื้อบนเว็บ และ `cargo test --workspace` จาก `backend` ตรวจ quote หมดอายุ การกดซ้ำ เจ้าของผิดคน และการซื้อชิ้นสุดท้ายพร้อมกัน

## Stripe test form และ order integration

ตั้งค่า Price และ test keys ตาม [STRIPE_INTEGRATION_TODO.md](../../STRIPE_INTEGRATION_TODO.md) เปิด `/stripe-checkout` ทดสอบบัตรสำเร็จ บัตรถูกปฏิเสธ และตรวจหน้า return จากอีก browser session ตรวจว่า sandbox ไม่มี order หรือการตัดสต็อก

จาก backend ใช้ cargo test -p api --test stripe_checkout_contract -- --ignored เพื่อทดสอบการเปิด demo Session และปฏิเสธผู้ใช้อื่นโดยใช้ test keys และฐานทดสอบแยก

หลังผูกกับ order ให้ตั้ง `STRIPE_CHECKOUT_TEST_ENABLED=true`, `STRIPE_ORDER_TEST_ENABLED=true` และเริ่ม worker ควบคู่ API บน HTTPS origin เดียวกัน แล้วทดสอบ signed webhook, event ซ้ำ, ยอดผิด, สกุลเงินผิด, กลับจาก Stripe ขณะยัง unpaid, ผลล่าช้า และการกู้คืนโดย inquiry จดผลบัญชี Stripe test แยกจากผล mock; ห้ามเปิด Live ก่อนได้รับอนุมัติ

## ผู้ช่วย AI และ New Chat

- Local ที่รัน API บนเครื่อง: ต้องลงชื่อเข้าใช้ Codex CLI ทางการก่อน (`codex login status` ต้องผ่าน) แล้วตั้ง `CODEX_AGENT_ENABLED=true` และ `CODEX_BIN` เป็น absolute path ของ binary API จะตรวจ login ตอนเริ่มและรายงาน `codex_available=true` เมื่อผ่านเท่านั้น ดูเงื่อนไขสิทธิ์ใน [ADR 03](../../docs/DECISIONS.md) ต้องยืนยันสิทธิ์แยกด้วย `CODEX_AUTOMATION_VERIFIED=true` ก่อนเปิดใช้งาน
- ตรวจ `GET/PUT /api/v1/admin/assistant`: เลือกโมเดล Codex ได้เฉพาะ `default` (ไม่ส่ง `-m`) และ `gpt-6.3-astra`; ค่าเก่าที่ไม่รองรับแสดงเป็น `default`; ขณะ Codex พร้อม การบันทึกผู้ช่วยหลักที่ไม่ใช่ Codex ต้องได้ `400` และหน้า Admin แสดง Claude Code/Google Antigravity เป็น `UNVERIFIED` พร้อมเหตุผลและปิด radio
- ตรวจการเลือก provider จากผลการทดสอบฝั่งเซิร์ฟเวอร์ การได้รับ HTTP 2xx หรือข้อความตอบกลับอย่างเดียวไม่ยืนยันว่าใช้บัญชีจริง
- ทดสอบ New Chat: สร้างข้อความและเพิ่มสินค้าในตะกร้า แล้วกดล้างแชท/ยืนยัน ตรวจ `GET /chat/messages` ว่าง, `GET /cart` เหมือนเดิม, เรียก `DELETE /api/v1/chat/messages` ซ้ำได้ `{"cleared":true}` และ SSE replay ด้วย `Last-Event-ID` เดิมไม่มี `message.delta`/`message.completed`; regression tests: `cargo test -p api --test web_contract clear_chat_is_owner_scoped_idempotent_preserves_cart_and_does_not_replay_messages` และ `cargo test -p api --test admin_contract verified_codex_is_reported_locked_as_primary_and_normalizes_legacy_models`
