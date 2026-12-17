# Implementation Plan · เว็บไซต์, Stripe Checkout และการตั้งค่าผู้ช่วย

**Branch** `develop` · **Feature** `001-enable-dual-channel-checkout` · **Revision** 2.0 · **Updated** 2026-12-16

[Feature spec](spec.md) · [Product spec](../../spec.md) · [Research](research.md) · [Data model](data-model.md) · [Quickstart](quickstart.md)

## Technical Context

Next.js App Router และ TypeScript strict แสดงผลและ proxy ไปยัง Axum origin เดียวกัน Rust และ PostgreSQL เป็นเจ้าของ catalog, ราคา, สิทธิ์, order และ settlement Redis ไม่จำเป็น ใช้ worker/outbox เดิมสำหรับงาน payment ของร้าน Mock LLM และ mock payments เป็นค่าเริ่มต้น Stripe test form เรียก Checkout Sessions API รุ่น Dahlia โดยตรงจาก Rust และใช้ Stripe.js จาก CDN ทางการ ยืนยันบัญชี Stripe และ PromptPay availability ก่อนเปิดใช้กับร้าน

## Constitution Check

| หลัก | วิธีพิสูจน์ |
| --- | --- |
| I ราคากับสถานะ | เปรียบเทียบ quote, order snapshot, ยอด Stripe และผลบนหน้าเว็บเป็นจำนวนเต็มสตางค์ |
| II สิทธิ์กับข้อมูลลับ | ตรวจ session/CSRF, cross-session, key mode และ raw webhook signature เมื่อผูกกับ order |
| III ความยินยอม | ตรวจว่ามี order, reservation และ intent หลังยืนยันเท่านั้น และ rollback ทั้งหมดเมื่อจองไม่ได้ |
| IV การสร้างรายการ | ทดสอบ retry/reconnect, Stripe idempotency, inquiry และการกักรายการที่ไม่ทราบผล |
| V การปิดยอด | ทดสอบ event ซ้ำและสลับลำดับ รวม webhook แข่งกับ inquiry ตัดสต็อกได้ครั้งเดียว |

## ลำดับดำเนินการ

1. ปรับขอบเขตให้เป็นหน้าร้านเว็บ ถอด UI และทดสอบ Payment Link/PromptPay QR จำลอง ตรวจการเข้าถึงข้าม session และปุ่มยืนยัน
2. เพิ่ม Stripe Studio แบบทดสอบใน Axum และหน้า Next.js ใช้ test keys กับ Price ทดสอบจากบัญชีเดียวกัน ราคา demo แยกจากคำสั่งซื้อร้าน รายงานขั้นตอนที่ต้องตั้งค่าใน [STRIPE_INTEGRATION_TODO.md](../../STRIPE_INTEGRATION_TODO.md)
3. เพิ่ม admin login/RBAC และตัวเลือกผู้ช่วยตามด้านล่าง ทดสอบการเชื่อมและหมดอายุด้วย mock ก่อนรองรับผู้ให้บริการจริง
4. ผูก Stripe กับ order ที่ commit แล้วโดยเก็บ provider references บน payment attempt เดิม รับ verified Stripe events เข้าสู่ settlement เดิม ทดสอบ timeout และไม่เปิดรายการใหม่ถ้าพิสูจน์ไม่ได้ว่ารายการเดิมใช้ต่อไม่ได้
5. ตรวจกรณี Stripe test account จริงและความพร้อม PromptPay, reconciliation, security, rollback และอนุมัติ Live แยกจากการอนุมัติแผน

## เมนูตั้งค่าผู้ช่วย AI

เพิ่มเมนูด้านซ้ายในพื้นที่ Admin หลังมีระบบล็อกอินและ RBAC ตาม Phase 4 ใช้บริการตั้งค่าฝั่ง Rust ตรวจสิทธิ์ทุกคำขอและบันทึกการเชื่อม ยกเลิกการเชื่อม เปลี่ยนตัวหลัก และเลือกโมเดลต่อผู้ให้บริการโดยปกปิดข้อมูลรับรอง แสดงสถานะ `UNVERIFIED`, ยังไม่ได้เชื่อม, กำลังเชื่อมต่อ และเชื่อมแล้ว พร้อมจุดสีเขียวขณะผู้ใช้เปิดหน้าลงชื่อเข้าใช้ทางการของผู้ให้บริการในแท็บใหม่ การ์ดผู้ให้บริการเลือกใช้เป็นผู้ช่วยหลักได้ครั้งละหนึ่งเจ้าและมีตัวเลือกโมเดลของแต่ละเจ้า ผู้ให้บริการที่ยังไม่ผ่านการตรวจต้องแสดงเหตุผลและไม่ถูกนำไปใช้ตอบลูกค้าจริง ใช้ deterministic mock ทดสอบตั้งแต่ UI ถึงบริการโดยไม่ใช้บัญชีจริง

- **Codex** ตรวจ `account/login/start` ของ App Server ด้วยโหมด ChatGPT หรือ device code แยกการทดสอบลงชื่อเข้าใช้จากหลักฐานว่าสมาชิกมีสิทธิ์ใช้ตอบลูกค้าโดยอัตโนมัติ [Codex App Server](https://developers.openai.com/codex/app-server/)
- **Claude Code** ปิดการใช้บัญชี Subscription ของร้านตอบลูกค้าผ่านเว็บตามข้อกำหนด Anthropic ที่ห้ามแอปภายนอกรับส่งคำขอแทนผู้ใช้ด้วยบัญชีดังกล่าว การให้ผู้ใช้ลงชื่อเข้าใช้ไบนารีทางการด้วยบัญชีของตนเองอยู่ภายใต้เงื่อนไขแยกต่างหาก model selection ยังเก็บคีย์ `claude_code` สำหรับการใช้งาน manual แต่ subscription ของร้านปิด [Claude Code Legal and Compliance](https://code.claude.com/docs/en/legal-and-compliance)
- **Google Antigravity** ตรวจการลงชื่อเข้าใช้ `agy` และสิทธิ์สำหรับการเรียกอัตโนมัติจากเซิร์ฟเวอร์ด้วย Google AI Subscription ก่อนเปิดใช้งาน [Antigravity CLI](https://antigravity.google/docs/cli/)

เก็บการเชื่อมแยกตามผู้ให้บริการและบัญชีที่ยืนยันแล้ว ให้ Admin เลือกบัญชีผ่านหน้าลงชื่อเข้าใช้ของผู้ให้บริการ แสดงชื่อแพ็กเกจเมื่อมีหลักฐานจากผู้ให้บริการ และให้เลือกตัวหลักหรือตัวสำรองเฉพาะจากการเชื่อมที่ได้รับสิทธิ์สำหรับงานตอบลูกค้า

เกณฑ์ตรวจรับทดสอบการซ่อนเมนูและปฏิเสธ API สำหรับผู้ไม่มีสิทธิ์ การเชื่อมและเลิกเชื่อมผ่าน mock การเชื่อมสองผู้ให้บริการพร้อมกัน การปิดตัวเลือกที่ยังตรวจไม่ได้ การหมดอายุของการเชื่อม และการสลับตัวหลักโดยคง session กับตะกร้าเดิม การเรียกจริงต้องผ่านหลักฐานสิทธิ์และการทดสอบกับบัญชีที่ได้รับอนุญาต โดยไม่มี API key หรือ API credits เป็นทางสำรอง


## โครงสร้างและการย้ายข้อมูล

- `apps/web/src/app/stripe-checkout` เป็นหน้าและหน้า return `backend/crates/api/src/stripe_checkout.rs` ใช้ session และ CSRF เดิม สร้าง Session จำลองโดยใช้ idempotency key ที่ผูกกับ session
- งานผูก order อยู่ที่ Rust application, worker, provider adapter และ settling transaction เดิม เพิ่ม migration แบบ forward โดยรักษา order/attempt เก่า แยก mode ต่อ order และห้ามแปลง mock order เป็น Stripe order
- เก็บงานและผลตรวจ T001–T054 ไว้เพื่ออ้างอิงหลักฐานของรอบเดิม ใช้แผนนี้กับ [Phase 4–5](../phase-4-5.md) เป็นงานปัจจุบัน
