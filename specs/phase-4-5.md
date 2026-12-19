# งานหลังส่งมอบเส้นทางซื้อแรก

อ้างอิง [สเปกหลัก](../spec.md) ข้อ 8, 11, 14 และ [งาน Phase 0–3](001-enable-dual-channel-checkout/tasks.md) ใช้เลข Phase ตามสเปกหลัก รหัส P4 และ P5 แยกจาก T001–T054 ทุกงานต้องบันทึกผลจริง หลักฐานที่ปกปิดข้อมูล และเหตุผลที่ยังตรวจไม่ได้ใน `docs/PROGRESS.md` เว้นช่องไว้จนผ่าน

## Phase 4 — ส่งมอบ MVP ใน Mock Mode

เริ่มหลังเส้นทางซื้อบนเว็บไซต์ผ่าน mock ใช้ฐานทดสอบแยกและทดสอบสิทธิ์ทั้งกรณีอนุญาตและปฏิเสธ

- [x] P4-01 กำหนดตารางสิทธิ์และเพิ่ม Admin login, RBAC และ audit ตามข้อ 11 ทดสอบเรียก API โดยไม่มีสิทธิ์ ข้ามบทบาท และ session หมดอายุ ต้องไม่เปลี่ยนข้อมูล ตรวจย้อนหลังได้ว่าใครทำอะไรเมื่อใด
- [x] P4-02 หลัง P4-01 ทำหน้าจัดการสินค้า สต็อก โปรโมชันและค่าจัดส่ง ตรวจว่า quote ใหม่ใช้กฎใหม่ การปรับสต็อกไม่ทำลายยอดจอง และ order เดิมคงยอดเดิม
- [x] P4-03 หลัง P4-01 ทำหน้าตรวจ order คิวข้อยกเว้นและ reconciliation ใช้บริการตรวจสถานะเดิม ทดสอบผลล่าช้า ยอดผิดและผลซ้ำ ต้องไม่ตัดสต็อกซ้ำหรือให้แอดมินบังคับสถานะจ่ายสำเร็จ
- [x] P4-04 หลัง P4-01 ทำคิวส่งต่อพนักงานบนเว็บไซต์ ทดสอบลูกค้าขอคุย นโยบายไม่ชัด จ่ายผิดปกติและล้มเหลวซ้ำ ตรวจการรับงาน ปิดงานและสิทธิ์เห็นข้อมูล
- [x] P4-05 หลัง P4-03 และ P4-04 เพิ่ม metrics, correlation ID และแจ้งเตือน UNKNOWN กับคิวค้าง จำลองเหตุขัดข้อง ตรวจ logs ปกปิดข้อมูล ทดสอบขั้นตอนเก็บและลบข้อมูลตามนโยบาย รวมถึงกู้คืน backup ในฐานแยก
  - มี metrics และการแจ้งเตือนแบบสรุปจำนวน ทดสอบ backup/restore และล้างเซสชัน Admin หมดอายุในฐานแยกแล้ว เจ้าของยืนยันอายุเก็บข้อมูลลูกค้า 180 วันเมื่อ 18 ธ.ค. 2026 (ดู [SECURITY](../docs/SECURITY.md)) ทดสอบลบข้อมูลลูกค้าตาม cutoff 180 วันในฐานแยก `commerce_retention_test` แล้ว: ลบ chat messages 2 รายการและ address 1 รายการสำหรับ session ที่หมดอายุและไม่มี handoff ค้าง; session ที่มี handoff ค้างยังคงข้อความ/address ไว้; orders, settlements และ audit_logs ไม่เปลี่ยน (1 order, 1 settlement, 6 audit) ส่วน cargo test --workspace, clippy และ frontend typecheck/lint/build ผ่าน
- [ ] P4-07 หลัง P4-01 และ P4-04 เพิ่มเมนูตั้งค่าซ้ายในพื้นที่ Admin ให้เลือกบัญชี Subscription แยกตาม Claude Code, Codex และ Google Antigravity ที่ผ่านการตรวจสิทธิ์ และจัดลำดับสำรองตามข้อ 4 ตรวจสิทธิ์ฝั่ง server และ audit การเปลี่ยนค่า เชื่อมเฉพาะ Subscription ที่ลงชื่อเข้าใช้ผ่านช่องทางทางการและยืนยันสิทธิ์ตอบลูกค้าอัตโนมัติได้ รวมถึงตัวสำรอง โดยไม่ใช้ API key หรือ API credits ทดสอบสลับเองและอัตโนมัติเมื่อโควตาหมดบนเว็บ ด้วยตัวจำลอง แยกผลรายค่ายที่ยังทดสอบจริงไม่ได้ ห้ามรายงานว่าใช้งานจริงได้จากผลจำลอง
  - เมนู Admin เลือกผู้ช่วยหลักได้ครั้งละหนึ่งเจ้า เลือกโมเดลต่อผู้ให้บริการ และเปิดลิงก์ลงชื่อเข้าใช้ทางการพร้อมจุดสถานะกำลังเชื่อมต่อผ่าน UI แล้ว รวมถึงการสลับตัวจำลองผ่าน API ทั้งสามผู้ให้บริการยังรอยืนยันสิทธิ์ตอบลูกค้าอัตโนมัติ
  - ตรวจล่าสุด 18 ธ.ค. 2026: Codex CLI 0.178.0 ที่ลงชื่อเข้าใช้ ChatGPT ผ่าน `codex login status` และเรียกจริงได้ด้วย `default`/`gpt-6.3-astra` (ยืนยันจาก API/Playwright); API และ UI ล็อกผู้ช่วยหลักเป็น Codex เมื่อพร้อม, normalize ค่าเก่าเป็น `default`, และแสดง Claude Code/Google Antigravity เป็น `UNVERIFIED` พร้อมเหตุผลและปิดตัวเลือก (Claude Code ยังไม่ลงชื่อและปิดตามข้อกำหนด, Google Antigravity ไม่มี adapter และโควตาเหลือ 0%) เจ้าของยืนยันสิทธิ์ตอบลูกค้าอัตโนมัติของบัญชี Codex ปัจจุบันเมื่อ 18 ธ.ค. 2026 และบันทึกใน [ADR 03](../docs/DECISIONS.md) จึงตั้ง `CODEX_AUTOMATION_VERIFIED=true` ได้สำหรับบัญชีนั้น แต่ Claude Code/Google Antigravity ยังไม่มีหลักฐานและยังไม่ได้เป็นตัวสำรองที่ยืนยันแล้ว จึงคง P4-07 เปิดไว้
- [ ] P4-06 หลัง P4-02, P4-05 และ P4-07 ตรวจซ้ำPayment Link และ PromptPay QR จำลองและงาน Admin ตามข้อ 14 รวม accessibility, CI, scans, คู่มือ deploy และ rollback สรุปผลและข้อจำกัดก่อนปิด MVP
  - ตรวจซ้ำ 19 ธ.ค. 2026 บน stack ท้องถิ่น: Mock Mode (ปิด Stripe flags) Playwright ผ่าน 40, ข้าม 8 (Stripe-only), ล้มเหลว 0 รวม accessibility, admin, admin-assistant, new-chat, line-fixtures, web-link, web-qr, change-method และ receipt; Stripe Test Mode แยกสแตกด้วย test keys ผ่าน stripe-form 10/10 และ stripe-order 6/6 รวมบัตรถูกปฏิเสธ, คืนสต็อกเมื่อหมดอายุ, เปลี่ยนบัตรเป็น PromptPay และจ่ายผ่าน PromptPay; typecheck/lint ผ่าน. ยังคงเปิด P4-06 เพราะ P4-07 ยังรอ Claude Code และ Google Antigravity

## Phase 5 — Stripe Embedded Checkout

- [x] P5-01 ตรวจเอกสาร Checkout Sessions, Checkout Studio, idempotency, webhook และ PromptPay บันทึกใน [research](001-enable-dual-channel-checkout/research.md)
- [x] P5-02 พิสูจน์ Stripe Embedded Form กับ test account แยกจากคำสั่งซื้อร้าน ตรวจยอด ฿129, บัตรทดสอบถูกปฏิเสธ, บัตรทดสอบสำเร็จ, การกลับหน้า return และการปฏิเสธ session อื่นตาม [คู่มือ Stripe](../STRIPE_INTEGRATION_TODO.md)
- [x] P5-03 ใช้ worker หลัง commit สร้าง Stripe Session จาก order snapshot และเก็บ provider IDs บน attempt เพิ่ม webhook และ inquiry ที่ตรวจหลักฐานและส่งเข้า settlement เดิม ตรวจผลซ้ำ ยอดผิด timeout ผลล่าช้า และหมดอายุ เปลี่ยนวิธีจ่ายได้เมื่อพิสูจน์ว่ารายการเดิมใช้ต่อไม่ได้
  - Playwright กับ Stripe Test Mode และฐานข้อมูลแยกผ่าน 3 กรณี ชำระด้วยบัตรและตัดสต็อกครั้งเดียว คืนสต็อกเมื่อ Stripe ยืนยันหมดอายุ และเปลี่ยนจากบัตรไป PromptPay บนออเดอร์เดิมโดยคงยอดและเวลาหมดอายุไว้ จำกัดการเปลี่ยนเมื่อเหลือเวลาจองเกิน 31 นาทีจาก 35 นาที [วิธีทดสอบ](../STRIPE_INTEGRATION_TODO.md)
- [ ] P5-04 ตรวจ PromptPay และวิธีจ่ายที่บัญชี Stripe รองรับ ออกแบบอายุ session ให้สอดคล้องกับ reservation รวม audit, reconciliation, PDPA และ rollback ขออนุมัติ Live จากเจ้าของก่อนเปิดจริง
  - จ่ายผ่านหน้า Stripe-hosted PromptPay ใน Test Mode สำเร็จหลังเปลี่ยนจากบัตร ออเดอร์เป็น `PAID` มี settlement 1 รายการและตัดสต็อก 1 ชิ้น รอตรวจและอนุมัติการเปิด Live แยกต่างหาก
