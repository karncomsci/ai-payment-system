<!--
Sync Impact Report
Version 1.0.0 → 2.0.0. Scope: website checkout and Stripe. Required owner approval for Live remains.
Active design: spec.md, specs/001-enable-dual-channel-checkout, specs/phase-4-5.md.
-->

# AI Conversational Commerce Constitution

## I. เว็บไซต์ใช้ Rust สำหรับยอดและสถานะธุรกรรม

ใช้กฎเดียวสำหรับ catalog, ราคา, ส่วนลด, ค่าจัดส่ง, ภาษี, inventory, order และ settlement คำนวณ THB เป็นจำนวนเต็มสตางค์ด้วย checked arithmetic สถานะ order กับ payment แยกกัน UI แสดงข้อมูลแบบมีโครงสร้างหลัง Rust ตรวจ schema และสิทธิ์ ลูกค้าและ AI ไม่มีอำนาจกำหนดยอด เปลี่ยนสถานะ หรือสร้างหลักฐานการชำระ

## II. ตรวจเจ้าของข้อมูลทุกครั้งและเก็บค่าลับบนเซิร์ฟเวอร์

ตรวจ session และสิทธิ์ระดับทรัพยากรทุกครั้ง ใช้ Origin และ CSRF สำหรับ cookie-authenticated mutations จัดการสิทธิ์ผู้ดูแลด้วย RBAC และ audit ตรวจ Stripe webhook จาก raw body ก่อนประมวลผล กัน event replay คีย์ลับต้องอยู่ฝั่งเซิร์ฟเวอร์ จำกัด PII และห้ามขอข้อมูลบัตร CVV OTP หรือรหัสธนาคารในแชท

## III. ต้องยืนยัน quote และวิธีชำระก่อนสร้างรายการของร้าน

Rust ออก immutable quote ตรวจเวอร์ชัน เจ้าของ วิธีจ่าย และวันหมดอายุเมื่อกดยืนยัน การพิมพ์ยืนยันให้แสดงปุ่มเท่านั้น บันทึก consent, order, reservation, intent, idempotency key และ outbox ในธุรกรรม PostgreSQL เดียว ล้มเหลวให้ rollback ใช้ unique constraints และ row lock หรือ conditional update ป้องกันซื้อสินค้าชิ้นสุดท้ายซ้ำ

## IV. Backend สร้างรายการหลัง commit และใช้รายการเดิมเมื่อทำซ้ำ

Stripe checkout ของคำสั่งซื้อต้องเรียก API จาก Rust หลัง commit โดยใช้ยอดและอ้างอิงจาก order snapshot เครื่องมือ payment ใน mock MCP สงวนให้ worker ที่ตรวจสิทธิ์และ consent ใช้ intent และ idempotency key เดิมเมื่อกดซ้ำหรือกู้คืน จำกัด active attempt หนึ่งรายการต่อ order ถ้าไม่ทราบผลให้ตรวจสถานะก่อน retry และกักรายการเมื่อพิสูจน์ไม่ได้ว่ารายการเดิมใช้ต่อไม่ได้

## V. ยืนยันผลจากหลักฐานที่ตรวจสอบได้และตัดสต็อกครั้งเดียว

ตรวจ notification หรือ inquiry จากผู้ให้บริการ พร้อมอ้างอิง บัญชี ยอด และสกุลเงิน การกลับจากหน้าชำระและคำบอกเล่าใช้เปิดหน้าตรวจสอบเท่านั้น ปิดยอดด้วยธุรกรรมเดียว เปลี่ยน payment เป็น SUCCEEDED และ order เป็น PAID ตัดสต็อกจาก reservation ครั้งเดียวและบันทึก outbox ห้าม event เก่าลดสถานะที่ชำระแล้ว ผลผิดยอด ซ้ำ หรือล่าช้าเข้าสู่ reconciliation โดยไม่จัดส่งหรือคืนเงินอัตโนมัติ

## สภาพแวดล้อมทดสอบและการเปิด Live

local/CI ใช้ Mock Mode, deterministic mock LLM, ฐานทดสอบแยกและป้าย TEST ห้ามให้ผู้ใช้ทั่วไป mark paid Stripe form ที่ใช้ทดสอบแบบแยกจากคำสั่งซื้อใช้ test keys และ Price ทดสอบเท่านั้น บันทึกข้อจำกัดและหลักฐานแยกจาก mock ห้ามสลับโหมดภายใน order เดียว การเปิด Live เริ่มหลังตรวจบัญชี ความปลอดภัย การกระทบยอด PDPA และ rollback พร้อมอนุมัติแยกจากเจ้าของระบบ

## เกณฑ์ตรวจรับ

ทดสอบ Payment Link และ PromptPay QR จำลอง ข้าม session, quote หมดอายุ, prompt injection, ยืนยันซ้ำพร้อมกัน, สินค้าชิ้นสุดท้าย, timeout, ยอดหรือสกุลเงินผิด และผลซ้ำ ตรวจ exactly-once stock และ outbox ทดสอบ Stripe test account และหลักฐาน webhook แยกเมื่อผูกคำสั่งซื้อ รัน Rust fmt, clippy, tests, frontend typecheck/lint/build, Playwright และ dependency/secret scans ตามขอบเขต บันทึกผลและเหตุผลที่ข้ามใน `docs/PROGRESS.md`

## Governance

Constitution นี้กำกับการวางแผน พัฒนา และตรวจรับร่วมกับ `spec.md` ฉบับ 2.0 ใช้ `AGENTS.md` สำหรับวิธีทำงานใน repository การแก้หลักการต้องได้รับความเห็นชอบจากเจ้าของระบบพร้อมผลกระทบ แผนย้ายหรือย้อนกลับ และวิธีทดสอบที่เกี่ยวข้อง การอนุมัติแผนไม่อนุญาตให้เปิด Live

**Version** 2.0.0 · **Ratified** 2026-12-16 · **Last Amended** 2026-12-16
