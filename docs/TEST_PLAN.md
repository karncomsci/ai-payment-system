# ตารางตรวจรับรุ่น 2.1

ใช้ [ข้อกำหนดปัจจุบัน](../specs/001-enable-dual-channel-checkout/spec.md) และ [ผลรันตามวันที่](PROGRESS.md) คู่กัน คอลัมน์สุดท้ายระบุชุดตรวจ ไม่รับรองผลจากชื่อไฟล์ ค่า FR-002 ถึง FR-008 แยกรายข้อจากกลุ่มเดิมโดยคงขอบเขตเดิม

| FR | Story และกรณี | งานที่เกี่ยวข้อง | จุดตรวจในโค้ด | ชุดตรวจ |
|---|---|---|---|---|
| FR-001 | ทุก US, E08 | T008 T026 T028 | api/session, application/identity | web_contract, admin_contract, stripe_order_contract |
| FR-002 | US1–2 E01 E06 | T009 T010 T017 | cart, pricing, AssistantWidget | cart_quote, shared_checkout |
| FR-003 | US1–2 E06 E08 | T017 T028 | cart::update_cart_item | cart_quote, web_contract |
| FR-004 | US1–2 E07 E10 | T016 T020 T021 | ai-orchestrator/chat, mcp-server | protocol, chat |
| FR-005 | US1–2 E07 | T020 T028 | Chat::run_turn, web::post_chat | chat, web-link |
| FR-006 | US1–2 E05 E06 E10 | T014 T017 T018 | quote, checkout | checkout, web_contract |
| FR-007 | US1–2 US4 E01 E02 | T011 T014 T018 T050 | checkout, inventory | checkout, last_item_cross_channel |
| FR-008 | US1–2 US4 E11 E17–19 | T022 T034–037 T066 | create_payment, method_change, stripe_checkout | recovery, change-method, stripe-order |
| FR-009 | US1–4 E02 E12 E15 | T029 T031 T036 T065 | events, PaymentCard | web_contract, web-link, web-qr, stripe-form |
| FR-010 | US1–2 US4 E13–15 E20–22 | T023–025 T051 T066 | settlement, reconcile | settlement, payment_lifecycle, cross_channel_recovery, worker/stripe_checkout |
| FR-011 | US3–4 E08 E12 E14 | T060–067 | stripe_checkout, stripe_order, Stripe | stripe_checkout_contract, stripe_order_contract, stripe-form, stripe-order |
| FR-012 | US5 E08 | T068–071 P4-07 | assistant_settings, admin/assistant | admin_contract, admin-assistant, หลักฐานสิทธิ์รายบัญชี |
| FR-013 | US6 E23–26 | T055–059 | receipt, mailer, ReceiptPrompt | receipt_contract, receipt |
| FR-014 | US7 E27–28 | T072–073 | web::clear_chat, events, AssistantWidget | web_contract, new-chat |
| FR-015 | US8 | T074–T076 T078 | web::validate_address_fields, normalize_phone, Storefront phone, 0017_phone_format.sql | web::tests, web_contract, mobile-cart-phone |
| FR-016 | US8 | T076–T078 | Storefront cart bar, globals.css, AssistantWidget | typecheck, lint, build, mobile-cart-phone |

ตรวจเสริมด้านความปลอดภัย (20 ธ.ค. 2026): `tests/e2e/security-headers.spec.ts` ตรวจ CSP/HSTS/XCTO/XFO/Referrer/Permissions บนหน้าเว็บและ `/api/health/live` ทั้ง desktop/mobile; `backend/crates/api/tests/web_contract.rs` ตรวจ rate limit การสร้าง session และเพดาน SSE; `admin_contract.rs` ตรวจ PBKDF2 600,000 รอบ การ login และยกเลิก admin session เมื่อเปลี่ยนรหัสผ่าน; ตรวจ migration `0018_runtime_role.sql` ว่า `commerce_app` สร้างตารางไม่ได้และ compose ผ่าน `MIGRATION_DATABASE_URL`; CI รัน `cargo audit --locked` และผลรันในเครื่องบันทึกใน PROGRESS.md

ก่อนปิด T054 ตรวจเว็บ mock ทั้ง Link และ QR แยก seed ต่อรอบ ยอด 215 บาท ขาย 2 เหลือ 3 จอง 0 เก็บ trace ที่ปกปิดข้อมูล ตรวจ Stripe Test ด้วยบัญชีทดสอบแยก รวมบัตรถูกปฏิเสธและ webhook จริง แยกผล UI จำลองจากผลผู้ให้บริการ ตรวจ T053 และ P4-06 ตามขอบเขตเดิม

## ภาคประวัติรุ่น 1.1

W/Q/L และ E03 E04 E09 E16 ในตารางเก่าเป็นรหัสประวัติ รวม LINE fixtures เท่านั้น สถานะรอด้านล่างเป็นบันทึกเดิม ให้ดูผลใหม่ใน PROGRESS.md

| ID | สิ่งที่ตรวจ | เว็บ | LINE fixtures | หลักฐาน |
|---|---|---|---|---|
|W1|เลือกเสื้อและจัดตะกร้า|รอ|—|—|
|W2|ตรวจยอดและสองตัวเลือก|รอ|—|—|
|W3|ยืนยันลิงก์เว็บ|รอ|—|—|
|W4|ตรวจผลเว็บ Link|รอ|—|—|
|Q1|เลือกเสื้อและรับราคา|รอ|—|—|
|Q2|ยืนยัน QR|รอ|—|—|
|Q3|แสดง QR ทดสอบ|รอ|—|—|
|Q4|ตรวจผล QR|รอ|—|—|
|L1|เลือกสินค้าในแชท|—|รอ|—|
|L2|ส่งที่อยู่ผ่าน LIFF|—|รอ|—|
|L3|ยืนยันในแชทและเปิด Link|—|รอ|—|
|L4|กลับแชทตรวจสถานะ|—|รอ|—|
|E01|สินค้าชิ้นสุดท้าย|รอ|รอ|—|
|E02|กดซ้ำและเชื่อมต่อใหม่|รอ|รอ|—|
|E03|LINE ส่ง webhook ซ้ำ|รอ|รอ|—|
|E04|ส่งข้อความครั้งแรกล้มเหลว|รอ|รอ|—|
|E05|หมดอายุก่อนยืนยัน|รอ|รอ|—|
|E06|ข้อมูลเปลี่ยน|รอ|รอ|—|
|E07|ข้ามขั้นตอน|รอ|รอ|—|
|E08|ผิดเจ้าของ|รอ|รอ|—|
|E09|ลายเซ็นผิด|รอ|รอ|—|
|E10|ดัดแปลงการยืนยัน|รอ|รอ|—|
|E11|สร้างรายการแล้วไม่ทราบผล|รอ|รอ|—|
|E12|หลักฐานไม่พอ|รอ|รอ|—|
|E13|ผลสำเร็จซ้ำ|รอ|รอ|—|
|E14|ผลผิดปกติ|รอ|รอ|—|
|E15|จ่ายไม่สำเร็จหรือหมดอายุ|รอ|รอ|—|
|E16|ขอรับลิงก์เดิมหลังหมดอายุ|รอ|รอ|—|
|E17|เปลี่ยนวิธีจ่ายบน Website|รอ|รอ|—|
|E18|ยืนยันวิธีใหม่|รอ|รอ|—|
|E19|หยุดการเปลี่ยนวิธี|รอ|รอ|—|
|E20|ครบกำหนดจองและยังไม่ทราบผล|รอ|รอ|—|
|E21|ครบเวลาที่ต่อแล้วยังไม่ทราบผล|รอ|รอ|—|
|E22|ได้ข้อยุติ|รอ|รอ|—|

รอ คือยังไม่รัน เมื่อไม่เกี่ยวกับช่องทางให้ระบุเหตุผลในหลักฐาน กรณีโจมตีหรือจำลองเหตุขัดข้องใช้ fixtures ในฐานแยกเท่านั้น ปกปิดข้อมูลส่วนตัวและเก็บ correlation ID เวลา commit จำนวนการเรียก MCP และผล provider

ทุกเส้นทางขาย 2 เหลือ 3 จอง 0 ยอด 21500 สตางค์ ตรวจการกดพร้อมกันและผลซ้ำจนแน่ใจว่าสร้างและปิดยอดครั้งเดียว ทดสอบแย่งชิ้นสุดท้ายสำเร็จหนึ่งราย อีกฝ่าย OUT_OF_STOCK แยกทดสอบหมดโควตาหลังแก้ตะกร้าและกรณีไม่มีสิทธิ์สำรอง

ตรวจต้นแบบแยกจาก E2E จริงตาม [MASTER](../design-system/MASTER.md) ไม่ใช้ภาพต้นแบบแทนหลักฐานระบบ

## ทดสอบ UI ต้นแบบแยกจากเกณฑ์ระบบจริง

จากรากโครงการใช้ `node design-system/review.test.cjs` เมื่อ Node หาโมดูล playwright และติดตั้ง Edge แล้ว ใช้ browser แบบ headless กับไฟล์ในเครื่อง สร้างภาพใน test-results/loom ตรวจ A/B/C ที่ 360, 390, 768, 1024 และ 1440px ภาษาไทย/อังกฤษ เส้นทางละ Link, QR และ LINE Link รวม 90 กรณี ตรวจราคาหมดอายุ ผลชำระหมดอายุ จำนวนสินค้า การล้นแนวนอน และการส่ง request ออกภายนอก ห้ามใช้ผลนี้ปิด W/Q/L/E ของระบบจริง
