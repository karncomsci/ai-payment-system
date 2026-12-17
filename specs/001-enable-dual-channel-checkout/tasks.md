---
description: "งานพัฒนาและตรวจรับเส้นทางซื้อแรกผ่าน Website และ LINE OA"
---

# Tasks — เส้นทางซื้อแรกผ่าน Website และ LINE OA

รายการ T001–T054 ด้านล่างเป็นหลักฐานของขอบเขตฉบับ 1.1 งานปัจจุบันและเกณฑ์ตรวจรับให้ใช้ [สเปกฉบับ 2.0](spec.md), [แผนล่าสุด](plan.md) และ [Phase 4–5](../phase-4-5.md)

## วิธีใช้งาน

- พาธงานเริ่มจากราก repository ส่วนลิงก์เอกสารอ้างอิงเริ่มจากโฟลเดอร์ฟีเจอร์ เลข Phase ในไฟล์นี้ใช้จัดกลุ่มงาน เป้าหมายส่งมอบคือ Phase 3 ตามสเปกหลัก
- **ก่อน** ระบุงานที่ต้องเสร็จโดยตรง รวมเงื่อนไขของงานเหล่านั้นด้วย **รองรับ** อ้าง FR, SC และรหัส Given/When/Then ใน feature spec
- [P] ทำพร้อมงานอิสระได้หลังงานก่อนหน้าครบ [US1]–[US3] ระบุเส้นทาง P1 งานเขียนเทสต์ก่อนพัฒนาให้ยืนยันว่าเทสต์จับพฤติกรรมที่ขาดได้ก่อน แล้วรันให้ผ่านในงานพัฒนาและจุดตรวจของชุดนั้น
- ทุกงานใช้ Mock Mode บันทึกผลจริงใน `docs/PROGRESS.md` เมื่อจบชุด หากติดสิทธิ์หรือยังไม่รันให้ระบุเหตุผลและเว้น checkbox ไว้

## Phase 1 — Setup และเอกสารก่อนพัฒนา

เป้าหมายคือกำหนดขอบเขตที่ทดสอบได้และเริ่มระบบจำลองได้โดยไม่ใช้บัญชีจริง

- [X] T001 ระบุวิธีส่งต่องาน Claude Code, Codex และ Gemini CLI ใน `docs/PROGRESS.md` พร้อมงานค้าง ไฟล์เปลี่ยน ผลตรวจและขั้นถัดไป ตรวจ `git rev-parse --show-toplevel` รักษาประวัติเดิม หากไม่มี repo ให้เริ่ม Git ที่รากโครงการ สร้าง `.gitignore` ก่อนเพิ่มไฟล์ กำหนดขอบเขต Phase 0–3 ลำดับส่งมอบ และตารางหลักฐาน ใน `docs/PRD.md`, `docs/IMPLEMENTATION_PLAN.md`, `docs/TEST_PLAN.md`, `docs/PROGRESS.md` · **ก่อน** ไม่มี · **รองรับ** FR-001 · **ตรวจ** ใช้ `git check-ignore -v` ตรวจ `.env`, `.env.local`, `target/`, `node_modules/`, `.next/` และตรวจว่า `.env.example` กับ lockfiles ไม่ถูกละเว้น ตรวจพบ –, –, – และ E01–E22 ครบ มีช่องผล fixtures กับ LINE จริงแยกกัน
- [X] T002 [P] สำรวจ LINE OA ทดสอบ สิทธิ์ Messaging API, LINE Login/LIFF, reply/push และ HTTPS สำหรับ webhook ฟอร์มและลิงก์ TEST ระบุพร้อมหรือขาดพร้อมผู้ประสานงานใน `docs/SECURITY.md` โดยไม่บันทึกค่าลับ หากขาดให้เดินงานจำลองต่อและตรวจจริงใน T048 บันทึกขอบเขตความเชื่อถือ threat model การปกปิดข้อมูลและข้อห้าม Live ใน `docs/ARCHITECTURE.md`, `docs/SECURITY.md`, `docs/PAYSO_INTEGRATION.md` · **ก่อน** T001 · **รองรับ** FR-003 FR-009 · **ตรวจ** ตรวจเส้นทางปลอมผู้ใช้ ส่งซ้ำและจ่ายผิดยอดได้ มีหลักฐานหรือ UNVERIFIED ราย capability ตาม spec.md ข้อ 8
- [X] T003 [P] บันทึกตารางสิทธิ์ Claude, Codex และ Gemini ใน `docs/DECISIONS.md` แยก login สำหรับพัฒนา การใช้ MCP จำลอง และสิทธิ์ตอบลูกค้าอัตโนมัติผ่าน subscription พร้อมหลักฐานหรือ UNVERIFIED ตรวจเอกสารทางการตาม research.md บันทึกเวอร์ชันที่เข้ากันได้ของ stack และ MCP พร้อมโครงสร้าง repo เผยแพร่ OpenAPI จากต้นฉบับฟีเจอร์ ใน `docs/DECISIONS.md`, `contracts/openapi.yaml` · **ก่อน** T001 · **รองรับ** FR-005 FR-007 · **ตรวจ** มีแหล่งและวันที่ตรวจ ลินต์สัญญาผ่านครบ 18 operations ตรงต้นฉบับ ห้ามตรึงเวอร์ชันที่เดา
- [X] T004 [P] ทำต้นแบบกดได้ใน `design-system/prototype.html` ใช้ข้อมูลสมมติทั้งเว็บ Link, QR และ LINE ผ่านฟอร์มจำลอง กำหนดรูปแบบมือถือ ไทย/อังกฤษ focus สถานะจ่าย TEST และข้อผิดพลาด ใน `design-system/MASTER.md` · **ก่อน** T001 · **รองรับ** FR-007 · **ตรวจ** ลองกดจากตะกร้าผ่านยอด 215 บาทและการยืนยันถึงผลสำเร็จหรือหมดอายุโดยไม่ส่งข้อมูลจริง บันทึกผลและแก้ปัญหาที่ขวางการซื้อก่อน T006 ทบทวนแบบที่ 360–1440 px ครบห้าขนาดตาม quickstart พร้อมคำแนะนำ QR เครื่องเดียว
- [X] T005 [P] ตั้ง Rust workspace ตามแผน พร้อม API, worker, MCP binary, shared crates และการตั้งค่า mock ใน `backend/Cargo.toml`, `backend/Cargo.lock`, `backend/crates/` · **ก่อน** T002, T003, T004 · **รองรับ** FR-005 FR-009 · **ตรวจ** cargo check --workspace --locked ผ่านและการตั้งค่า Live ในชุดทดสอบทำให้เริ่มไม่ได้
- [X] T006 [P] ตั้ง Next.js App Router, strict TypeScript, Tailwind และ scripts ตาม lockfile ใน `apps/web/package.json`, `apps/web/tsconfig.json`, `apps/web/playwright.config.ts`, `tests/e2e/` · **ก่อน** T002, T003, T004 · **รองรับ** FR-007 · **ตรวจ** ติดตั้งจาก lockfile ได้ typecheck ผ่านและ Playwright ค้นหา smoke test ใน tests/e2e ได้
- [X] T007 ตั้ง CI ใน `.github/workflows/ci.yml` สำหรับ push และ pull request ใช้ mock โดยไม่พึ่ง secret จริง ตั้ง Compose, readiness, same-origin proxy, PostgreSQL แยก test DB และโหมด LINE fixtures ใน `compose.yaml`, `.env.example`, `backend/crates/api/src/health.rs` · **ก่อน** T005, T006 · **รองรับ** FR-009 · **ตรวจ** ตรวจ workflow และรันคำสั่ง CI ในเครื่อง ได้แก่ `cargo fmt --check`, `cargo check --workspace`, frontend typecheck/lint, secret scan และ `docker compose config` ต้องผ่าน แยกผลบน runner ถ้ายังไม่มี remote ให้บันทึกรอตรวจ ใช้ mock LLM/payment โดยไม่มี credentials จริง ชุดทดสอบปฏิเสธ DB ที่ไม่ใช่ test

## Phase 2 — แกนธุรกรรมร่วม

ทุกช่องทางต้องผ่าน T025 ก่อนเริ่มงานเฉพาะเส้นทาง ใช้ PostgreSQL จริงในฐานทดสอบแยก ตรวจจากจำนวนแถวและประวัติ provider จำลอง

- [X] T008 [P] สร้าง session และขอบเขตสิทธิ์ข้อมูลลูกค้า ใน `backend/migrations/0001_sessions.sql`, `backend/crates/application/src/identity.rs` ตาม [data-model.md](data-model.md) `sessions.channel`, `sessions.owner`, `sessions.expires_at`, `sessions.destination`, `sessions.userId`, `chat_messages.session`, `chat_messages.client_message_id` · **ก่อน** T007 · **รองรับ** FR-001 FR-003 E08 · **ตรวจ** ทดสอบ cookie หมดอายุ ผู้ใช้ข้ามช่องทาง และข้อความรหัสเดียวซ้ำ ต้องไม่รั่วหรือบันทึกซ้ำ
- [X] T009 [P] คำนวณสตางค์ THB ด้วย checked i64 กฎส่วนลด ค่าส่ง ภาษีและการปัดเศษ ใน `backend/crates/domain/src/money.rs`, `backend/crates/domain/src/pricing.rs` · **ก่อน** T007 · **รองรับ** FR-001 FR-002 · **ตรวจ** unit test ได้ 21500 สตางค์ตามตัวอย่าง ปฏิเสธ overflow และคูปองผิดโดยไม่ลดราคา
- [X] T010 สร้าง catalog ตะกร้า กฎราคา ที่อยู่และ snapshot ราคา พร้อม seed ร้านตัวอย่าง ใน `backend/migrations/0002_catalog.sql`, `backend/seeds/mock.sql` ตาม [data-model.md](data-model.md) `addresses.owner`, `addresses.cart`, `form_grants.owner`, `form_grants.cart`, `form_grants.cart_version`, `form_grants.channel`, `form_grants.purpose`, `form_grants.token_hash`, `form_grants.expires_at`, `form_grants.used_at`, `variants.SKU`, `inventory.variant`, `inventory.available`, `inventory.reserved`, `inventory.sold`, `carts.owner`, `carts.channel`, `carts.version`, `cart_items.cart`, `cart_items.variant`, `cart_items.quantity`, `quotes.cart`, `quotes.cart_version`, `quotes.owner`, `quotes.channel`, `quotes.version`, `quotes.address_ref`, `quotes.address_version`, `quotes.shipping_option`, `quotes.expires_at`, `quotes.subtotal_minor`, `quotes.discount_minor`, `quotes.shipping_minor`, `quotes.tax_minor`, `quotes.amount_minor`, `quotes.currency`, `quotes.methods`, `quotes.rule_version`, `quotes.tax_policy`, `quote_items.variant`, `quote_items.quantity`, `quote_items.unit_price_minor` · **ก่อน** T008, T009 · **รองรับ** FR-001 FR-002 E06 · **ตรวจ** รัน migration บน DB ว่างและทดสอบกู้คืนในฐานแยก seed ได้เสื้อดำ M ห้าตัว ปฏิเสธ SKU ซ้ำและยอดติดลบ
- [X] T011 สร้าง action, consent, order และ reservation พร้อม FK และข้อบังคับตามแบบ ใน `backend/migrations/0003_checkout.sql` ตาม [data-model.md](data-model.md) `confirmation_actions.action_hash`, `confirmation_actions.session`, `confirmation_actions.owner`, `confirmation_actions.channel`, `confirmation_actions.quote`, `confirmation_actions.version`, `confirmation_actions.method`, `confirmation_actions.purpose`, `confirmation_actions.generation`, `confirmation_actions.expiry`, `confirmation_actions.order`, `consents.quote`, `consents.generation`, `consents.confirmation_ref`, `consents.owner`, `consents.session`, `consents.channel`, `consents.method`, `consents.version`, `consents.confirmed_at`, `consents.purpose`, `consents.order`, `consents.expiry`, `consents.amount_minor`, `consents.currency`, `orders.quote_id`, `orders.cart_id`, `orders.cart_version`, `orders.generation`, `orders.status`, `inventory_reservations.order_id`, `inventory_reservations.variant_id`, `inventory_reservations.qty`, `inventory_reservations.state`, `inventory_reservations.original_deadline`, `inventory_reservations.hold_until`, `inventory_reservations.extended_at` · **ก่อน** T010 · **รองรับ** FR-004 FR-005 E02 · **ตรวจ** ลอง insert ซ้ำทั้ง consent รุ่นเดียวและคนละ quote บนตะกร้ารุ่นเดียว ต้องไม่เกิด order หรือยอดจองซ้ำ
- [x] T012 สร้าง intent, attempt, event และ settlement รวม unique index แบบมีเงื่อนไข ใน `backend/migrations/0004_payment.sql` ตาม [data-model.md](data-model.md) `payment_intents.consent_id`, `payment_intents.order_id`, `payment_intents.generation`, `payment_intents.idempotency_key`, `payment_intents.method`, `payment_intents.mode`, `payment_intents.merchant_ref`, `payment_attempts.intent_id`, `payment_attempts.order_id`, `payment_attempts.provider`, `payment_attempts.mode`, `payment_attempts.provider_ref`, `payment_attempts.status`, `payment_attempts.verified_at`, `payment_attempts.artifact`, `payment_attempts.expiry`, `payment_events.provider`, `payment_events.mode`, `payment_events.event_key`, `settlements.order_id`, `settlements.provider`, `settlements.mode`, `settlements.provider_ref` · **ก่อน** T011 · **รองรับ** FR-006 FR-010 E13 · **ตรวจ** SQL test ปฏิเสธ active attempt ที่สอง event เดิม และ settlement ซ้ำต่อ order
- [x] T013 สร้าง inbox, outbox, session events และ audit ใช้ lease กับ SKIP LOCKED แล้ว commit ก่อนทำงานเครือข่าย ใน `backend/migrations/0005_events.sql`, `backend/crates/infrastructure/src/jobs.rs` ตาม [data-model.md](data-model.md) `line_inbox.destination`, `line_inbox.webhookEventId`, `line_inbox.payload`, `line_inbox.state`, `line_inbox.lease_until`, `line_inbox.attempts`, `line_inbox.next_run_at`, `outbox_jobs.kind`, `outbox_jobs.business_key`, `outbox_jobs.state`, `outbox_jobs.lease_until`, `outbox_jobs.attempts`, `outbox_jobs.next_run_at`, `session_events.session_id`, `session_events.kind`, `session_events.sequence`, `session_events.resource_ref`, `session_events.correlation_id`, `audit_logs.correlation_id` · **ก่อน** T012 · **รองรับ** FR-006 FR-008 · **ตรวจ** ทดสอบสอง worker รับงานเดียวได้ทีละตัว กู้ lease หมดอายุได้ ไม่มี secret ใน log

- [X] T014 [P] เขียน integration test ยืนยันพร้อมกัน กดซ้ำหลัง quote หมดอายุ กดครั้งแรกตรงเส้นตาย แก้ราคาและบังคับ rollback กลางตะกร้า ใน `backend/crates/application/tests/checkout.rs` · **ก่อน** T013 · **รองรับ** FR-004 FR-005 FR-006 E02 E05 E06 E10 · **ตรวจ** จับการสร้างซ้ำได้ เมื่อผ่านต้องคืน order/intent/key เดิมเฉพาะคำขอเดิม และไม่มีแถวค้างหรือ MCP เมื่อ rollback
- [X] T015 [P] เขียน test ใช้นาฬิกาควบคุม แข่ง inquiry กับผลซ้ำ จำลอง timeout สลิป redirect ผิดยอด จ่ายช้าและผิดลำดับ ใน `backend/crates/worker/tests/payment_lifecycle.rs` · **ก่อน** T013 · **รองรับ** FR-009 FR-010 E11 E12 E13 E14 E15 E20 E21 E22 · **ตรวจ** ตรวจจำนวน settlement, paid event และการย้ายสต็อก ทดสอบ 14:00, 14:15 และ restart ตาม quickstart รวมกรณีคืนครั้งเดียว
- [X] T016 [P] เขียน contract test rmcp จริงสำหรับ discovery, schema, สิทธิ์และการเรียกก่อน commit ใน `backend/crates/mcp-server/tests/protocol.rs` · **ก่อน** T013 · **รองรับ** FR-004 FR-005 E07 E11 · **ตรวจ** เครื่องมือสร้างเงินหายจากรายการ AI และปฏิเสธ direct call หรือ confirmation_ref เดี่ยว ไม่มี provider call ก่อน commit

- [X] T017 ทำบริการค้นหา ตรวจสต็อก อัปเดตจำนวนด้วย expected_version และออก quote ตามที่อยู่และรุ่นกฎ ใน `backend/crates/application/src/cart.rs`, `backend/crates/application/src/quote.rs` ตาม [data-model.md](data-model.md) `carts.version`, `cart_items.quantity`, `quotes.version`, `quotes.expires_at` · **ก่อน** T014 · **รองรับ** FR-001 FR-002 FR-003 E06 · **ตรวจ** เพิ่ม แก้ ลบได้ ปฏิเสธรุ่นเก่า ที่อยู่คนอื่น และ invalidate quote เมื่อข้อมูลเปลี่ยน
- [X] T018 ตรวจเจ้าของและ action เดิมก่อนตรวจอายุครั้งแรก ล็อก cart, quote และ variant เรียง ID บันทึก consent, order, reservation, intent/key, attempt และ create job ใน transaction เดียว ใน `backend/crates/application/src/checkout.rs`, `backend/crates/application/src/inventory.rs` ตาม [data-model.md](data-model.md) `consents.confirmation_ref`, `orders.quote_id`, `inventory.available`, `inventory.reserved`, `payment_intents.idempotency_key` · **ก่อน** T017 · **รองรับ** FR-004 FR-005 FR-006 E01 E02 E05 E10 · **ตรวจ** รัน T014 ผ่าน รวม concurrent confirm และ OUT_OF_STOCK ที่ไม่มีงานชำระ
- [X] T019 [P] ทำ provider จำลองที่ค้นด้วย merchant reference ได้ ควบคุม success, failure, expiry, cancellation และ timeout เฉพาะผู้ทดสอบ ใน `backend/crates/infrastructure/src/mock_payment.rs`, `backend/crates/worker/src/test_harness.rs` · **ก่อน** T015, T016, T018 · **รองรับ** FR-009 FR-010 E11 E15 · **ตรวจ** key เดิมได้รายการเดิม แยกผลสร้างกับผลจ่าย ปฏิเสธผู้ใช้ทั่วไปและไม่มี public mark-paid
- [X] T020 [P] ทดสอบสลับผู้ให้บริการจำลองสามตัวเมื่อโควตาหมดที่ชั้นบริการด้วยบริบท WEB และ LINE ตรวจบริบทเดิม ข้ามตัวที่ไม่มีสิทธิ์ Subscription หรือยังไม่พร้อมลงชื่อเข้าใช้ ไม่ส่งข้อมูลข้ามเจ้าของ ไม่ใช้ API key หรือ API credits แม้ทุก Subscription จะใช้ไม่ได้ ไม่เพิ่มสินค้าหรือสร้างธุรกรรมซ้ำ และส่งต่อเมื่อหมดทุกตัว ใช้ prompt ข้อ 12, mock LLM ไทย/อังกฤษ และบริบทขั้นต่ำ ตรวจ schema ทั้งเข้าออกและจำกัด tool ตามสิทธิ์ ใน `prompts/sales-agent.system.md`, `prompts/tool-policies.json`, `backend/crates/ai-orchestrator/src/chat.rs` · **ก่อน** T015, T016, T018 · **รองรับ** FR-001 FR-003 FR-004 E07 · **ตรวจ** ทดสอบ prompt injection และพิมพ์ยืนยัน ได้ปุ่มเท่านั้น ไม่สามารถออก consent เรียก create หรือเห็นข้อมูลเจ้าของอื่น
- [X] T021 บันทึกผลแยก Claude Code, Codex และ Google Antigravity CLI กับ server จำลองผ่าน stdio ทดสอบ initialize, tools/list, tools/call และปฏิเสธสิทธิ์สร้างเงิน ยืนยันวิธีลงชื่อเข้าใช้ Subscription ทางการและเวอร์ชันหรือระบุรอตรวจรายตัวใน `docs/PROGRESS.md` แยกผล handshake ออกจากสิทธิ์ตอบลูกค้าอัตโนมัติ ต่อ host/server ผ่าน stdio ตาม channels.md แยก principal ของ AI และ worker ตรวจ binding ก่อนเรียก create_payment_link หรือ create_promptpay_qr ใน `backend/crates/mcp-server/src/main.rs`, `backend/crates/ai-orchestrator/src/mcp.rs` · **ก่อน** T019, T020 · **รองรับ** FR-005 FR-006 FR-009 E07 · **ตรวจ** T016 ผ่าน มี initialize, tools/list, tools/call จริง และปฏิเสธวิธีที่ไม่ตรง consent
- [X] T022 อ่าน create job หลัง commit ตรวจยอด reference และชนิด artifact ก่อนเก็บผล กู้สถานะ UNKNOWN ผ่าน inquiry ด้วย key เดิม ใน `backend/crates/worker/src/create_payment.rs`, `backend/crates/worker/tests/recovery.rs` · **ก่อน** T021 · **รองรับ** FR-005 FR-006 E11 · **ตรวจ** หยุด worker หลัง commit และหลัง provider รับคำขอแล้วเริ่มใหม่ ต้องมี provider create เดียว ถ้าพิสูจน์ไม่ได้หยุดส่งซ้ำ
- [X] T023 รวม notification และ inquiry ตรวจผู้ให้บริการ ร้าน order ยอด สกุลเงิน เวลาและ reference ล็อก order ถึง inventory แล้วปิดยอดพร้อม outbox ใน `backend/crates/application/src/settlement.rs` · **ก่อน** T022 · **รองรับ** FR-010 E12 E13 E14 E15 · **ตรวจ** T015 ส่วนปิดยอดผ่าน SUCCEEDED และ PAID ครั้งเดียว ไม่ downgrade ผลเก่าไม่เพิ่มยอด ผลผิดปกติส่งตรวจสอบ
- [X] T024 ทำงานตรวจซ้ำและกักสต็อกเมื่อ UNKNOWN ต่อเวลาจากกำหนดเดิมครั้งเดียว 15 นาทีแล้วส่ง REVIEW_REQUIRED โดยไม่ต่ออายุลิงก์หรือ QR ใน `backend/crates/worker/src/reconcile.rs` ตาม [data-model.md](data-model.md) `inventory_reservations.original_deadline`, `inventory_reservations.hold_until`, `inventory_reservations.extended_at`, `inventory_reservations.state` · **ก่อน** T023 · **รองรับ** FR-010 E20 E21 E22 · **ตรวจ** T015 ผ่านทั้งหมด กักจนมีข้อยุติ จ่ายถูกต้องตัดครั้งเดียวหรือคืนครั้งเดียวเมื่อยืนยันว่าจ่ายต่อไม่ได้และไม่มียอดจ่าย
- [X] T025 ตรวจแกนร่วมตั้งแต่ตะกร้าถึงปิดยอดด้วย principal ทั้งสองช่องทางบนฐานทดสอบ ใน `backend/crates/worker/tests/shared_checkout.rs`, `docs/PROGRESS.md` · **ก่อน** T024 · **รองรับ** FR-001 FR-005 FR-006 FR-010 · **ตรวจ** cargo test --workspace ผ่าน T014–T016 และ recovery มีหลักฐาน commit ก่อน MCP และไม่พบการข้ามสิทธิ์

## Phase 3 — US1 · Website Payment Link (P1)

ทดสอบอิสระ – ผ่านเว็บเพียงช่องทางเดียว เปิดลิงก์ TEST แล้วกลับมาดู order เดิมผ่าน SSE

### งานทดสอบก่อนพัฒนา

- [X] T026 [P] [US1] เขียน contract tests เทียบ OpenAPI สำหรับ startSession, products, history, chat, events, cart, updateCart, address, quote, confirm, order, payment ใน `backend/crates/api/tests/web_contract.rs` · **ก่อน** T025 · **รองรับ** FR-001 FR-003 FR-005 FR-007 E08 · **ตรวจ** ตรวจ schema ข้อผิดพลาด CSRF การข้าม session และ SSE replay โดยไม่มี POST ซ้ำ ตรวจ Payment แบบ PENDING ต้องมี URL หรือ QR อย่างเดียวตรงวิธี ปฏิเสธทั้งคู่ ขาดทั้งคู่ ผิดวิธี และ artifact ในสถานะอื่น
- [X] T027 [P] [US1] เขียน Playwright จากการค้นหา แก้ตะกร้า กรอกที่อยู่ รับ quote ถึงเปิดลิงก์และ reconnect ใน `tests/e2e/web-link.spec.ts` · **ก่อน** T025 · **รองรับ** FR-007 FR-009 E02 E08 · **ตรวจ** ตรวจปุ่มก่อนยืนยัน ไม่มีลิงก์ก่อนกด และยืนยันว่าเลข order เดิมหลัง reconnect ทดสอบส่งต่อ URL ไป session อื่นหรือไม่มี cookie ต้องไม่เห็นข้อมูล ทดสอบ เฉพาะส่วนสรุปยอดก่อนรวม QR

### งานพัฒนาและเชื่อมต่อ

- [X] T028 [US1] ทำ Axum routes ตาม T026 ผูก session cookie, Origin, CSRF, rate limit และ object authorization กับบริการร่วม ใน `backend/crates/api/src/web.rs`, `backend/crates/api/src/session.rs` · **ก่อน** T026, T027 · **รองรับ** FR-001 FR-002 FR-003 FR-005 E08 · **ตรวจ** ทดสอบคำสั่งและการอ่านผ่านตามสัญญา ค่าเงินจาก client ไม่เปลี่ยนยอด session อื่นอ่านไม่ได้
- [X] T029 [US1] ส่ง chat delta และสถานะผ่าน SSE พร้อม Last-Event-ID ตรวจสิทธิ์ก่อนส่ง ตัด event ซ้ำและอ่าน snapshot เมื่อ cursor เก่า ใน `backend/crates/api/src/events.rs`, `apps/web/src/lib/events.ts` · **ก่อน** T028 · **รองรับ** FR-003 FR-007 E02 E08 · **ตรวจ** T026 ผ่าน ตัดเครือข่ายแล้วกลับมาข้อความครบ ไม่มี URL เก่าหรือข้อมูลข้าม session และ fallback สถานะได้
- [X] T030 [US1] ทำหน้าค้นหา แชท streaming ตะกร้า ฟอร์มที่อยู่และ quote ปุ่มตามวิธีที่เปิดใช้ ใน `apps/web/src/app/page.tsx`, `apps/web/src/components/QuoteReview.tsx` · **ก่อน** T029 · **รองรับ** FR-001 FR-002 FR-004 · **ตรวจ** และส่วนยอดของ ได้ 200 − 20 + 35 = 215 บาท เห็นภาษีและเวลาหมดอายุ ตรวจสองตัวเลือกซ้ำเมื่อรวม QR
- [X] T031 [US1] แสดงลิงก์ TEST และสถานะจาก backend ทำหน้า mock ที่ตรวจ session เจ้าของผ่าน GET payment และเทียบ URL ปัจจุบัน วิธี สถานะ รุ่นและอายุ ตาม contracts/channels.md เข้าจากมือถือได้โดยไม่เปิดสิทธิ์จำลองผลแก่ลูกค้า ใน `apps/web/src/components/PaymentCard.tsx`, `apps/web/src/app/mock/checkout/page.tsx` · **ก่อน** T030 · **รองรับ** FR-003 FR-007 FR-009 E08 · **ตรวจ** ตรวจ HTTPS host ที่อนุญาตก่อนเปิด แสดงยอดและเลขอ้างอิงตรงกัน กลับจากหน้าแล้วไม่แสดง PAID ก่อนผลยืนยัน ปฏิเสธลิงก์ส่งต่อผิดเจ้าของและ URL รุ่นเก่าโดยไม่แสดงข้อมูล
- [X] T032 [US1] จำลองโควตาหมดหลังแก้ตะกร้า ตรวจว่าไม่ส่งคำสั่งซ้ำและยังเป็นเจ้าของเดิม แล้ว รัน Website Payment Link ครบเส้นทาง รวมกดพร้อมกันและ reconnect ใน `tests/e2e/web-link.spec.ts`, `docs/PROGRESS.md` · **ก่อน** T031 · **รองรับ** FR-005 FR-006 FR-007 E02 · **ตรวจ** T027 ผ่าน มี Link เดียว 21500 สตางค์ order เดิม PAID ขาย 2 พร้อมขาย 3 จอง 0 ยังไม่ปิด จนผ่าน T037 แนบ trace ปกติตาม quickstart.md ด้วย correlation ID แสดงเวลา commit ก่อน MCP create_payment_link 1 ครั้งต่อการยืนยันใหม่ของเส้นทางหลัก อีกวิธี 0 ครั้ง และ provider create 1 ครั้ง

## Phase 4 — US2 · Website PromptPay QR (P1)

ทดสอบ – บนเว็บโดยตรงจาก seed ใหม่ ไม่ต้องจ่ายผ่าน Link หรือใช้แอปธนาคาร กรณีสลับวิธีทดสอบเพิ่มแยกจากเส้นทางหลัก

### งานทดสอบก่อนพัฒนา

- [x] T033 [P] [US2] เขียน Playwright ตั้งแต่ค้นหา เลือก QR ตรวจช่วงก่อนกดและผลจำลองหลังยืนยัน ใน `tests/e2e/web-qr.spec.ts` · **ก่อน** T032 · **รองรับ** FR-007 FR-009 · **ตรวจ** ตรวจว่า QR พอดีจอ มี TEST และคำแนะนำเครื่องเดียว ไม่มีลิงก์จ่ายอื่นในรายการเดียวกัน
- [x] T034 [P] [US2] เขียน contract tests สำหรับ requestChange, changeStatus, confirmChange ทั้งสองทิศและกดซ้ำ ใน `backend/crates/api/tests/method_change.rs` · **ก่อน** T032 · **รองรับ** FR-006 E17 E18 E19 · **ตรวจ** ยกเลิกไม่สำเร็จ จ่ายแล้ว หรือ UNKNOWN ต้องไม่สร้าง intent ใหม่ ตรวจ generation เก่าพร้อมกัน ปฏิเสธ AWAITING_CONFIRMATION ที่ขาด action หรือ expires_at และห้ามส่งทั้งสองฟิลด์ในสถานะอื่น ตรวจ 409 ระหว่างยกเลิก

### งานพัฒนาและเชื่อมต่อ

- [x] T035 [US2] ยกเลิกรายการเดิมนอก transaction ตรวจผลก่อนออก action ใหม่ ล็อกตรวจการจองและ generation อีกครั้งเมื่อกด สร้าง consent และ intent/key ใหม่พร้อม outbox ใน `backend/crates/application/src/method_change.rs`, `backend/crates/api/src/method_change.rs` ตาม [data-model.md](data-model.md) `orders.generation`, `confirmation_actions.generation`, `confirmation_actions.order`, `payment_intents.generation`, `payment_intents.idempotency_key` · **ก่อน** T033, T034 · **รองรับ** FR-006 E17 E18 E19 · **ตรวจ** T034 ผ่าน ใช้ order และ reservation เดิม มี active attempt เดียว และไม่ปล่อยสต็อกเพราะยกเลิกเพื่อเปลี่ยนวิธี
- [x] T036 [US2] ต่อปุ่ม QR กับ action ที่ถูกวิธี แสดง QR จำลองที่โอนเงินจริงไม่ได้และปุ่มสลับวิธีพร้อมยืนยันใหม่ ใน `apps/web/src/components/PromptPayCard.tsx`, `apps/web/src/components/PaymentCard.tsx`, `apps/web/src/components/QuoteReview.tsx` · **ก่อน** T035 · **รองรับ** FR-007 FR-009 E17 · **ตรวจ** เลือกเฉย ๆ ไม่มีการจอง เปลี่ยนแล้วซ่อน artifact เก่า ส่งคำสั่งล่าสุดเท่านั้น ยอดคงเดิม
- [x] T037 [US2] จำลองโควตาหมดหลังแก้ตะกร้า ตรวจว่าไม่ส่งคำสั่งซ้ำและยังเป็นเจ้าของเดิม แล้ว รัน QR ทั้งเส้นทางและเปลี่ยน Link ↔ QR รวมเปิดอีกแท็บกดซ้ำ ใน `tests/e2e/web-link.spec.ts`, `tests/e2e/web-qr.spec.ts`, `tests/e2e/change-method.spec.ts` · **ก่อน** T036 · **รองรับ** FR-005 FR-006 FR-007 E17 E18 E19 · **ตรวจ** T033 ผ่าน ผล 215 บาท PAID ขาย 2 เหลือ 3 จอง 0 สลับสำเร็จสร้างเพียงหนึ่ง intent ใหม่ต่อการยืนยันรุ่นใหม่ รัน Link ซ้ำและตรวจ เต็มรูปแบบ ต้องเห็นทั้ง Payment Link และ PromptPay QR บน quote เดียวก่อนกด แนบ trace ปกติตาม quickstart.md ด้วย correlation ID แสดงเวลา commit ก่อน MCP create_promptpay_qr 1 ครั้งต่อการยืนยันใหม่ของเส้นทางหลัก อีกวิธี 0 ครั้ง และ provider create 1 ครั้ง

## Phase 5 — US3 · LINE OA Payment Link (P1)

ใช้แชทหนึ่งต่อหนึ่งตั้งแต่ค้นหาจนกลับมาตรวจสถานะบนมือถือ แยกการตรวจ – ด้วย fixtures และการตรวจบน LINE OA จริง ห้ามใช้ผลชุดหนึ่งแทนอีกชุด

### งานทดสอบก่อนพัฒนา

- [X] T038 [P] [US7] สร้าง fixtures ลงนามด้วย secret ทดสอบและเขียน contract tests lineWebhook ทั้ง batch ว่าง ผสม event เก่าใหม่ ลายเซ็นผิด และ raw body เปลี่ยนช่องว่าง ใน `backend/crates/api/tests/line_webhook.rs`, `backend/crates/api/tests/fixtures/line/` · **ก่อน** T032 · **รองรับ** FR-003 FR-008 E08 E10 · **ตรวจ** ตรวจ 401 ก่อน parse หาก MAC ผิด ไม่มีงานจากกลุ่มหรือ destination ผิด และ 5xx เมื่อเก็บ inbox ไม่สำเร็จ
- [X] T039 [P] [US7] เขียน contract tests formSession, address และ resolveLineMockCheckout สำหรับ grant และ ID token ทดสอบ ใน `backend/crates/api/tests/line_form.rs` · **ก่อน** T032 · **รองรับ** FR-003 FR-004 E05 E08 · **ตรวจ** ปฏิเสธ URL เดี่ยว sub อื่น audience ผิด อายุเกิน ใช้ซ้ำและตะกร้าคนละรุ่น ตรวจว่า formSession คืน cart_id พร้อม csrf_token ปฏิเสธ cart_id สลับ ตรวจกรณีเจ้าของเปิดลิงก์หลังใช้ grant แล้วและผู้อื่นเปิด URL เดียวกันไม่ได้
- [X] T040 [P] [US7] เขียน test จำลอง reply ล้มเหลว push timeout ขอรับซ้ำ และลิงก์หมดอายุ ใน `backend/crates/worker/tests/line_delivery.rs` · **ก่อน** T032 · **รองรับ** FR-006 FR-008 · **ตรวจ** ตรวจ URL เดิมรายไบต์ จำนวน provider create คงเดิมและไม่มี URL เมื่อหมดอายุ

### งานพัฒนาและเชื่อมต่อ

- [X] T041 [US7] ตรวจ X-Line-Signature ด้วย HMAC-SHA256 จาก raw bytes และ channel secret เทียบ Base64 ที่ถอดแล้วแบบ constant time ก่อน JSON ตรวจ destination และ source.userId บันทึก inbox พร้อมงานก่อนตอบ 2xx ใน `backend/crates/api/src/line_webhook.rs`, `backend/crates/worker/src/line_inbox.rs` ตาม [data-model.md](data-model.md) `line_inbox.destination`, `line_inbox.webhookEventId`, `line_inbox.state` · **ก่อน** T038, T039, T040 · **รองรับ** FR-003 FR-008 · **ตรวจ** T038 ผ่าน webhookEventId ซ้ำใน OA เดียวมีงานเดียวแม้ redelivery flag เป็นเท็จ
- [X] T042 [US7] ทำฟอร์ม LIFF ตรวจ ID token ฝั่ง server ทั้ง issuer, audience, expiry และ sub เทียบผู้ส่งจริง แลก grant ครั้งเดียวเป็น session จำกัดสิทธิ์ คืน cart_id ของ grant และ csrf_token ตรวจ cart_id กับรุ่นที่ผูกก่อนบันทึก ทำ resolveLineMockCheckout ตาม channels.md แยกสิทธิ์เปิดลิงก์ด้วย LINE ID token ของเจ้าของ ใน `backend/crates/api/src/line_checkout.rs`, `apps/web/src/app/mock/checkout/page.tsx`, `backend/crates/api/src/line_form.rs`, `apps/web/src/app/line/address/page.tsx` ตาม [data-model.md](data-model.md) `form_grants.cart`, `form_grants.owner`, `form_grants.token_hash`, `form_grants.used_at`, `form_grants.expires_at` · **ก่อน** T041 · **รองรับ** FR-003 FR-004 E08 · **ตรวจ** T039 ผ่าน เก็บเฉพาะที่อยู่จำเป็น คืน address_ref ไปตะกร้า LINE เดิม ไม่ส่ง PII เข้า AI
- [X] T043 [US7] เชื่อม AI กับบริการร่วม ส่ง quote และปุ่ม postback ด้วย action_ref ตรวจผู้ส่ง session ช่องทาง รุ่น quote ตะกร้า อายุและ LINK เท่านั้น ใน `backend/crates/worker/src/line_chat.rs` ตาม [data-model.md](data-model.md) `confirmation_actions.session`, `confirmation_actions.owner`, `confirmation_actions.channel`, `confirmation_actions.quote`, `confirmation_actions.version`, `confirmation_actions.method` · **ก่อน** T042 · **รองรับ** FR-001 FR-004 FR-005 E05 E07 E08 E10 · **ตรวจ** ทดสอบผู้ใช้อื่น ปุ่มหมดอายุ ขอ QR และพิมพ์ยืนยันไม่สร้างรายการ การกดถูกต้องเรียก MCP หลัง commit
- [X] T044 [US7] ทำ reply ครั้งเดียวและ push ตามสิทธิ์ แยก retry ข้อความจาก create job ตรวจสถานะก่อนส่ง ใช้ retry key เดิมสำหรับ push เดิมเมื่อรองรับ ใน `backend/crates/infrastructure/src/line_client.rs`, `backend/crates/worker/src/line_delivery.rs` ตาม [data-model.md](data-model.md) `outbox_jobs.kind`, `outbox_jobs.business_key`, `outbox_jobs.attempts`, `outbox_jobs.next_run_at` · **ก่อน** T043 · **รองรับ** FR-006 FR-008 E11 · **ตรวจ** T040 ผ่าน ส่งเฉพาะ URL เดิมที่ยังใช้ได้ หากหมดอายุแจ้งเลขและสถานะ หากจ่ายแล้วแจ้งผล UNKNOWN ให้ inquiry ไม่มีสิทธิ์สร้าง payment

### LINE fixtures — local/CI

- [X] T045 [US7] ยิง webhook เดิมพร้อมกันและหลัง restart แล้วส่ง event ID ใหม่จากปุ่มเดิม ใน `backend/crates/worker/tests/line_redelivery.rs` · **ก่อน** T044 · **รองรับ** FR-006 FR-008 E02 · **ตรวจ** event เดิมมี inbox เดียว ปุ่มเดิมต่าง event ได้ order, reservation, intent, key และ provider create อย่างละหนึ่ง
- [X] T046 [US7] บังคับส่ง Payment Link ครั้งแรกล้มเหลวแล้ว retry และขอลิงก์ในห้องเดิม ทดสอบอีกครั้งหลังหมดอายุ ใน `backend/crates/worker/tests/line_delivery.rs` · **ก่อน** T044 · **รองรับ** FR-008 · **ตรวจ** URL ที่ยังใช้ได้ตรงทุกไบต์ order/intent และยอดจองเดิม จำนวน create ไม่เพิ่ม หลังหมดอายุไม่มี URL หรือรายการใหม่
- [X] T047 [US7] จำลองโควตาหมดหลังแก้ตะกร้า ตรวจว่าไม่ส่งคำสั่งซ้ำและยังเป็นเจ้าของเดิม แล้ว รัน – ด้วย webhook และ delivery fixtures รวมฟอร์มและเปิด mock checkout บน mobile viewport โดยไม่ใช้ LINE credentials ใน `tests/e2e/line-fixtures.spec.ts`, `docs/PROGRESS.md` · **ก่อน** T045, T046 · **รองรับ** FR-005 FR-008 FR-009 · **ตรวจ** บันทึกหัวข้อ LINE fixtures พร้อมผล T038–T046 แยกจากมือถือจริง เห็น 215 บาท PAID เลขเดิม ขาย 2 เหลือ 3 จอง 0 ส่งต่อ URL ให้ LINE user อื่นต้องไม่เห็นข้อมูลหรือจ่ายได้ และไม่สร้างรายการเพิ่ม แนบ trace ปกติตาม quickstart.md ด้วย correlation ID แสดงเวลา commit ก่อน MCP create_payment_link 1 ครั้งต่อการยืนยันใหม่ของเส้นทางหลัก อีกวิธี 0 ครั้ง และ provider create 1 ครั้ง

### LINE OA จริง — ช่องทางทดสอบที่ได้รับอนุญาต

- [ ] T048 [US7] ทบทวนรายการความพร้อมจาก T002 ตรวจเอกสาร LINE ล่าสุดและสิทธิ์ reply/push ตั้งค่าช่องทดสอบกับ LINE Login provider เดียวกัน ตรวจ HTTPS ของ webhook, LIFF และ Mock Payment Link จากมือถือภายนอก ใน `docs/TEST_PLAN.md`, `docs/DECISIONS.md` · **ก่อน** T044 · **รองรับ** FR-003 FR-008 FR-009 · **ตรวจ** LINE ส่ง webhook ที่ตรวจลายเซ็นได้ มือถือเปิดฟอร์มและลิงก์ TEST ได้ ไม่มี localhost หรือเครื่องมือจำลองผลเปิดสาธารณะ หากขาดสิทธิ์ให้คงงานรอตรวจ
- [ ] T049 [US7] รันแชท LINE OA จริงบนมือถือ กรอกที่อยู่ กด postback เปิด Mock Payment Link จำลองจ่ายด้วยผู้ทดสอบและกลับมาถามสถานะ ตรวจ reply และเส้นทาง push ตามสิทธิ์ ใน `docs/PROGRESS.md`, `docs/evidence/line-oa.md` · **ก่อน** T047, T048 · **รองรับ** FR-005 FR-008 FR-009 · **ตรวจ** บันทึกหัวข้อ LINE OA จริง พร้อมเวลา อุปกรณ์ correlation ID และภาพปกปิดข้อมูล ยืนยัน order เดิม 215 บาท PAID ขาย 2 เหลือ 3 จอง 0 หากยังไม่ทดสอบห้ามติ๊กผ่าน แนบ trace ปกติตาม quickstart.md ด้วย correlation ID แสดงเวลา commit ก่อน MCP create_payment_link 1 ครั้งต่อการยืนยันใหม่ของเส้นทางหลัก อีกวิธี 0 ครั้ง และ provider create 1 ครั้ง

## Phase 6 — ตรวจข้ามช่องทางและปิดรอบส่งมอบ

งานอัตโนมัติเริ่มได้เมื่อชุด fixtures พร้อม การตรวจรับสุดท้ายต้องมีหลักฐานมือถือจริงด้วย

- [X] T050 [P] ตั้งสต็อก 1 ให้เว็บกับ LINE คนละคนมี quote พร้อมกัน ใช้ barrier ปล่อยเว็บ confirm และ worker จาก signed postback พร้อมกัน ทดสอบเว็บทั้ง Link และ QR บังคับสลับฝ่ายชนะ ใน `backend/crates/api/tests/last_item_cross_channel.rs` · **ก่อน** T037, T047 · **รองรับ** FR-005 FR-006 E01 · **ตรวจ** ผู้ชนะเดียว มี order, reservation, intent และ provider create อย่างละหนึ่ง ผู้แพ้ OUT_OF_STOCK ไม่มี payment สต็อกไม่ติดลบ
- [X] T051 [P] ทดสอบทั้งสามเส้นทางด้วยการกดซ้ำ restart และผลสำเร็จซ้ำแข่ง inquiry ระหว่างกักยอดให้ลูกค้าอีกช่องทางแย่งซื้อ ใน `backend/crates/worker/tests/cross_channel_recovery.rs` · **ก่อน** T037, T047 · **รองรับ** FR-006 FR-010 E02 E13 E14 E20 E21 E22 · **ตรวจ** มีหนึ่ง settlement และ paid event ต่อ order ไม่มี downgrade หรือขายเกิน กักหลัง 15 นาทีจนได้ข้อยุติ ผลล่าช้าต้องส่งตรวจสอบ
- [X] T052 [P] ตรวจเว็บและฟอร์ม LINE ที่ 360, 390, 768, 1024, 1440 px สองภาษา keyboard zoom และ screen reader ใน `tests/e2e/accessibility.spec.ts`, `docs/evidence/web.md` · **ก่อน** T037, T047 · **รองรับ** FR-007 · **ตรวจ** ตรวจภาพจริงไม่ล้นจอ QR ครบ focus ถูกต้อง อ่านสถานะได้ มีหลักฐานปกปิดข้อมูล
- [X] T053 ขยาย CI จาก T007 ให้ครบเกณฑ์ข้อ 14 และทดลองจาก checkout ใหม่ตาม quickstart.md ด้วย mock และ test DB แยก ใน `.github/workflows/ci.yml`, `README.md`, `docs/PROGRESS.md` · **ก่อน** T050, T051, T052 · **รองรับ** FR-003 FR-009 · **ตรวจ** บันทึกผล Compose, cargo fmt --check, clippy -D warnings, cargo test --workspace, frontend typecheck/lint/test/build, Playwright, dependency และ secret scans พร้อมเหตุผลที่ข้าม ห้ามรายงานขั้นที่ไม่ได้รันว่าผ่าน
- [ ] T054 เทียบผลการส่งมอบกับทุก FR และสถานการณ์ทั้ง 38 ข้อ รวมหลักฐาน LINE fixtures และ LINE OA จริงแยกหัวข้อ ใน `docs/PROGRESS.md`, `docs/TEST_PLAN.md` · **ก่อน** T049, T053, T059 · **รองรับ** · **ตรวจ** ผ่านเมื่อหลักฐานครบทุกข้อ ทั้งสามเส้นทางผ่านพร้อมกัน ใช้ Mock Mode และไม่มีช่องว่างที่กระทบการตรวจรับ

## Phase 7 — US4 · ใบเสร็จ PDF และ Email (P1)

ต่อจากการชำระสำเร็จทุกช่องทาง ใช้ข้อมูลจาก order และ settlement ที่ตรวจสอบแล้วเท่านั้น ไม่เก็บ email หลังส่งเสร็จ

### งานทดสอบก่อนพัฒนา

- [X] T055 [P] [US6] เขียน contract tests สำหรับ GET /orders/{id}/receipt (render PDF), POST /orders/{id}/receipt/email (ส่ง email) ตรวจ auth เจ้าของ order สถานะ PAID เท่านั้น เนื้อหา PDF ตรง snapshot และ email validation ใน `backend/crates/api/tests/receipt_contract.rs` · **ก่อน** T032 · **รองรับ** FR-013 E23 E24 E25 · **ตรวจ** ปฏิเสธ order ที่ไม่ใช่ PAID ปฏิเสธ session ข้ามเจ้าของ ตรวจ PDF มีฟิลด์ครบและไม่มี payment URL ตรวจ email format validation
- [X] T056 [P] [US6] เขียน Playwright ตรวจ popup ใบเสร็จหลังชำระสำเร็จ กด download PDF กรอก email ถูก กรอก email ผิดรูปแบบ และปิด popup โดยไม่กรอก email ใน `tests/e2e/receipt.spec.ts` · **ก่อน** T032 · **รองรับ** FR-013 E23 E24 E25 E26 · **ตรวจ** PDF เปิดได้และมีเนื้อหาครบ popup ปรากฏอัตโนมัติหลัง PAID แต่ปิดได้ ตรวจ error message เมื่อ email ผิดรูปแบบ

### งานพัฒนาและเชื่อมต่อ

- [X] T057 [US6] สร้าง PDF ฝั่ง server จาก order snapshot และ settlement ตาม FR-013 ไม่รับข้อมูลจาก client เข้ามาแทรก ใน `backend/crates/application/src/receipt.rs`, `backend/crates/api/src/receipt.rs` · **ก่อน** T055, T056 · **รองรับ** FR-013 E23 · **ตรวจ** T055 ผ่าน PDF มีเลข order วันที่ รายการสินค้า ส่วนลด ค่าส่ง ยอดรวม ที่อยู่จัดส่ง ไม่มี payment URL หรือ QR จริง render ได้ที่ 360px ขึ้นไป
- [X] T058 [US6] ส่ง email พร้อม PDF แนบผ่าน SMTP หรือ transactional email service ใน mock mode ตรวจ format email ก่อนส่ง ไม่เก็บ email หลังส่ง ไม่ retry อัตโนมัติ ใน `backend/crates/infrastructure/src/mailer.rs`, `backend/crates/worker/src/send_receipt.rs` · **ก่อน** T057 · **รองรับ** FR-013 E24 E25 E26 · **ตรวจ** T056 ผ่าน mock SMTP รับ email ได้ครั้งเดียวต่อคำขอ ส่งล้มเหลวแจ้ง error และ fallback download ได้ ไม่มี email ค้างในฐานข้อมูล
- [X] T059 [US6] เพิ่ม popup ใบเสร็จในหน้า order สถานะ PAID บน Website ปุ่ม "พิมพ์ใบเสร็จ" เปิด PDF tab ใหม่ ช่อง email optional กด "ส่ง" เรียก POST receipt/email แสดง success/error ตาม E24 E25 ทดสอบ LINE OA ส่งลิงก์ receipt ใน push message หลัง PAID ใน `apps/web/src/components/ReceiptPrompt.tsx`, `apps/web/src/app/order/[id]/page.tsx`, `backend/crates/worker/src/line_delivery.rs` · **ก่อน** T058 · **รองรับ** FR-013 E23 E24 E25 E26 · **ตรวจ** T056 ผ่าน Website แสดง popup อัตโนมัติ LINE ส่งลิงก์ receipt ในแชทเดิม กด download ไม่ต้องกรอก email ส่ง email แล้วปิด popup โดยไม่ถามซ้ำ

## Phase 8 — US3 · Stripe Checkout Form ใน test mode (P1)

ทดสอบด้วย demo Price จากบัญชีทดสอบ ไม่มี order หรือ stock mutation

### งานทดสอบก่อนพัฒนา

- [ ] T060 [P] [US3] เขียน contract tests สำหรับ POST /stripe/checkout-sessions และ GET /stripe/checkout-sessions/{id} ตรวจ session ownership, client secret และสถานะจาก Stripe ใน `backend/crates/api/tests/stripe_checkout_contract.rs` · **ก่อน** T032 · **รองรับ** FR-011 E08 · **ตรวจ** ปฏิเสธ session ของผู้ใช้อื่น ตรวจ raw body ที่เปลี่ยนและลายเซ็นผิด
- [ ] T061 [P] [US3] เขียน Playwright ตรวจ mount และ confirm ใน iframe ด้วยบัตรทดสอบ หน้า return แสดงผลที่ Rust ตรวจจาก Stripe ใน `tests/e2e/stripe-form.spec.ts` · **ก่อน** T032 · **รองรับ** FR-011 · **ตรวจ** mount และ confirm สำเร็จ ปฏิเสธกับบัตรที่ถูกปฏิเสธ

### งานพัฒนาและเชื่อมต่อ

- [ ] T062 [US3] ทำ Axum routes สร้าง Checkout Session ด้วย test keys และ Price ID ใช้ Stripe.js จาก CDN ทางการ ใน `backend/crates/api/src/stripe_checkout.rs`, `backend/crates/infrastructure/src/stripe.rs` · **ก่อน** T060, T061 · **รองรับ** FR-011 · **ตรวจ** T060 ผ่าน ส่ง JSON client secret ได้
- [ ] T063 [US3] ทำหน้า `/stripe-checkout` และหน้า return ตรวจ session ของเจ้าของผ่าน Rust ใน `apps/web/src/app/stripe-checkout/page.tsx`, `apps/web/src/app/stripe-checkout/return/status.tsx` · **ก่อน** T062 · **รองรับ** FR-011 · **ตรวจ** T061 ผ่าน mount และ confirm ได้ใน iframe

## Phase 9 — US4 · จ่ายคำสั่งซื้อผ่าน Stripe Checkout (P1)

ผูก Stripe กับ order ที่ commit แล้ว ใช้ signed webhook หรือ inquiry

### งานทดสอบก่อนพัฒนา

- [ ] T064 [P] [US4] เขียน contract tests สำหรับ POST /orders/{id}/stripe-checkout ตรวจ auth เจ้าของ order สถานะ PENDING_PAYMENT ใน `backend/crates/api/tests/stripe_order_contract.rs` · **ก่อน** T032 · **รองรับ** FR-011 FR-009 E08 · **ตรวจ** ปฏิเสธ order ของผู้ใช้อื่น ปฏิเสธ order ที่ไม่ใช่ PENDING_PAYMENT
- [ ] T065 [P] [US4] เขียน Playwright ตรวจเปิด Stripe Checkout จาก order และกลับมาดูสถานะ ใน `tests/e2e/stripe-order.spec.ts` · **ก่อน** T032 · **รองรับ** FR-011 FR-009 · **ตรวจ** เปิด form ได้ กลับมาดูสถานะ order เดิม

### งานพัฒนาและเชื่อมต่อ

- [ ] T066 [US4] ทำ stripe_order.rs ผูก Stripe Session กับ order snapshot รับ verified events เข้า settlement เดิม ใน `backend/crates/api/src/stripe_order.rs`, `backend/crates/worker/src/stripe_checkout.rs` · **ก่อน** T064, T065 · **รองรับ** FR-011 FR-010 · **ตรวจ** T064 ผ่าน signed webhook, inquiry, ยอดไม่ตรง, timeout, late payment
- [ ] T067 [US4] แสดงปุ่มเปิด Stripe Checkout ใน PaymentCard เมื่อ order รอชำระ ใน `apps/web/src/components/PaymentCard.tsx` · **ก่อน** T066 · **รองรับ** FR-011 · **ตรวจ** T065 ผ่าน เปิด form ได้

## Phase 10 — US5 · ตั้งค่าผู้ช่วย AI (P1)

Admin เชื่อมบัญชี Subscription แยกตามผู้ให้บริการ เลือกผู้ช่วยหลักและโมเดล

### งานทดสอบก่อนพัฒนา

- [ ] T068 [P] [US5] เขียน contract tests สำหรับ GET/PUT assistant settings ตรวจ RBAC, provider_order, automatic_fallback, provider_models ใน `backend/crates/api/tests/admin_contract.rs` · **ก่อน** T032 · **รองรับ** FR-012 E08 · **ตรวจ** ปฏิเสธผู้ไม่มีสิทธิ์ ตรวจ validation โมเดล
- [ ] T069 [P] [US5] เขียน Playwright ตรวจเมนูตั้งค่าผู้ช่วย AI ใน Admin ใน `tests/e2e/admin-assistant.spec.ts` · **ก่อน** T032 · **รองรับ** FR-012 · **ตรวจ** แสดงการ์ดผู้ให้บริการ ปุ่มเชื่อมต่อ จุดสีเขียว

### งานพัฒนาและเชื่อมต่อ

- [ ] T070 [US5] ทำ assistant_settings.rs พร้อม migration 0012 และ 0015 ตรวจสิทธิ์ทุกคำขอ ใน `backend/crates/api/src/assistant_settings.rs`, `backend/migrations/0012_mock_assistant_settings.sql`, `backend/migrations/0015_assistant_models.sql` · **ก่อน** T068, T069 · **รองรับ** FR-012 · **ตรวจ** T068 ผ่าน RBAC และ validation
- [ ] T071 [US5] ทำหน้า Admin ตั้งค่าผู้ช่วย AI ใน `apps/web/src/app/admin/assistant.tsx` · **ก่อน** T070 · **รองรับ** FR-012 · **ตรวจ** T069 ผ่าน

## Dependencies & Execution Order

```text
T001–T007 → T008–T025 → US1 T026–T032
 ├─ US2 T033–T037 ──────────────┐
 ├─ US3 T038–T044 → T045–T047 ──┴→ T050–T052 → T053
 │ └──→ T048 + T047 → T049
 │ T049 + T053 → T054
 └─ US4 T055–T056 → T057 → T058 → T059 ──→ T054
```

## ตัวอย่างงานขนาน

| ชุด | หลังงาน | งานที่แยกไฟล์และทำพร้อมกันได้ |
|---|---|---|
| แกนร่วม | T013 | T014 การยืนยัน, T015 ผลจ่าย, T016 สิทธิ์ MCP |
| US1 | T025 | T026 สัญญาเว็บ และ T027 Playwright Link |
| US2 | T032 | T033 ทดสอบ QR และ T034 สัญญาสลับวิธี |
| US3 | T032 | T038 webhook, T039 ฟอร์ม และ T040 การส่งข้อความ |
| US4 | T032 | T055 contract tests และ T056 Playwright receipt |
| ตรวจรวม | T037, T047 และ T059 | T050 สต็อก, T051 การกู้คืน และ T052 การเข้าถึง |

## Implementation Strategy

เริ่มด้วยแกนร่วมและ US1 เป็นเส้นทางแรกสำหรับสาธิตภายใน จากนั้นทำ US2, US3 และ US4 พร้อมกันได้ US4 ต้องการ order สถานะ PAID จึงเริ่มได้หลัง T032 ผ่าน
ตรวจแต่ละเส้นทางจาก seed ใหม่ตาม [quickstart.md](quickstart.md) ด้วยยอด 215 บาทและการขายสองตัวเพียงครั้งเดียว
แยกผลอัตโนมัติ T047 ออกจากผลมือถือจริง T049 หาก T048 หรือ T049 รอตรวจให้เดินงาน T050–T053 ต่อได้ แต่ห้ามปิด T054
ติดตามงานผู้ดูแลและ Payso ใน [รายการงาน Phase 4–5](../phase-4-5.md) หลัง T054
