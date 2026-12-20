# Threat model และความพร้อม LINE

| ภัย | การป้องกันและวิธีพิสูจน์ |
|---|---|
|ปลอม session หรือยืมลิงก์|ตรวจ cookie HttpOnly, SameSite, Secure บน HTTPS, Origin และ CSRF ตรวจเจ้าของทุก request, SSE และ tool สลับ session แล้วต้องปฏิเสธโดยไม่เปิดข้อมูล|
|ปลอม LINE|ตรวจ HMAC-SHA256 ของ raw bytes ก่อน parse ตรวจ destination, user และ token issuer, audience, expiry, subject ผูก grant กับตะกร้าและรุ่น ใช้ครั้งเดียว ลายเซ็นเสียหรือเปลี่ยนคนต้องไม่มีผลเขียน|
|กดและส่งซ้ำ|unique event และ action, transaction กับ outbox ส่งพร้อมกันแล้วต้องได้ order และ intent เดิม|
|แก้ยอดหรือแอบอ้างจ่าย|ยึดยอดฝั่ง server ตรวจ merchant, reference, currency, amount และสถานะกับหลักฐานที่ยืนยันได้ ทดสอบสลิป redirect หรือยอดผิดต้องไม่ PAID|
|Prompt injection|แยก principal ของ worker จำกัด tool และ URL ปลายทาง ตรวจ direct call ต้องล้มเหลวก่อนถึง provider|
|ข้อมูลรั่ว|ไม่ส่ง token เบอร์ ที่อยู่หรือ payload เต็มไป model และ logs เก็บ secret ฝั่ง server แยก environment จำกัดสิทธิ์และอายุข้อมูล ใช้ correlation ID ปกปิดหลักฐาน|

## การเสริมความปลอดภัยตามข้อเสนอ OWASP · 20 ธันวาคม 2026

- **CSRF และ session**: token ผูกกับ session ด้วย HMAC-SHA256 โดย derive key จาก `csrf_salt` (`backend/crates/api/src/session.rs`); LINE form ใช้คีย์ signing แยกจาก `channel_secret`; main ตั้ง `Secure` อัตโนมัติเมื่อ origin เป็น HTTPS และปฏิเสธ `SESSION_COOKIE_SECURE=false` กับ origin HTTPS (`backend/crates/api/src/main.rs`)
- **Rate limiting**: ใช้ key ต่อ client จาก forwarding headers (`x-forwarded-for`/`x-real-ip`) พร้อมเพดาน global (`session.rs`, `line_form.rs`, `admin.rs`) ได้แก่สร้าง session 60/นาที/client และ 300/นาที global, LINE form 30/นาที/client และ 600/นาที global, admin login 60/นาที/client, 20/นาที/handle และ 300/นาที global
- **Admin**: PBKDF2-HMAC-SHA256 600,000 รอบ, รหัสผ่าน 8–128 ตัวอักษร, ไม่เก็บ/ยอมรับ token login เดิม, `provision` สร้างรหัสผ่านสุ่ม, เปลี่ยนรหัสผ่านแล้วลบ `admin_sessions` ใน transaction เดียว, login อัปเกรด hash เดิมที่รอบต่ำ
- **SSE และ worker**: จำกัด 4 stream ต่อ session และ 256 stream รวมทั้งโปรเซส với RAII permit ปล่อยช่องเมื่อ stream หลุด (`events.rs`); Codex CLI ถูกบังคับ `--sandbox read-only` เสมอ ไม่มี override และบน Linux ตั้ง `PR_SET_DUMPABLE=0` ก่อน spawn (`main.rs`)
- **ฐานข้อมูล least privilege**: migration ใช้ `MIGRATION_DATABASE_URL` แยกจาก runtime `DATABASE_URL`; `0018_runtime_role.sql` เตรียม role `commerce_app` ที่มีเฉพาะ DML/sequence/function บน local commerce DB (ไม่มี DDL) ตาม `compose.yaml`
- **Security headers**: `apps/web/src/lib/security-headers.ts` และ Caddy ตั้ง CSP, HSTS, `X-Content-Type-Options`, `X-Frame-Options`, `Referrer-Policy`, `Permissions-Policy`, COOP/CORP ให้หน้าเว็บและ `/api`; CSP อนุญาตเฉพาะ origin ตัวเองรวมถึง Stripe Checkout Form ทางการ (`https://js.stripe.com` และ `https://*.stripe.com` สำหรับ frame/connect) โดยคง `frame-ancestors 'none'` และ `object-src 'none'`
- **Supply chain**: CI รัน `cargo audit` หลังติดตั้ง `cargo-audit` และมี test ว่า runtime role สร้างตารางไม่ได้; `backend/.cargo/audit.toml` จำกัด ignore เฉพาะ 4 advisory ของ optional driver/transport ที่ไม่ได้เปิดใช้ (`sqlx-mysql`, `sqlx-sqlite` และ RMCP Streamable HTTP) ตามหลักฐาน `cargo tree -e features`; ผลรัน 0 vulnerabilities และ warning ที่เหลือ (chrono unmaintained, tokio `AsyncFd` unsound ที่ไม่ได้เรียกใช้) บันทึกใน [PROGRESS](PROGRESS.md)
- **ข้อจำกัดที่ยังไม่ทำในรอบนี้**: ยังไม่เปิด PostgreSQL Row-Level Security (ใช้ least-privilege role และ ownership checks ใน application แทน), ไม่มี OAuth/OIDC flow ของผู้ใช้ และไม่เปิด Live payments; งาน Phase 4–5 เดิม (`P4-06`, `P4-07`, `P5-04`) อยู่นอกขอบเขต

## รายการตรวจ LINE ณ 2026-12-16

เจ้าของยกเลิกงาน LINE OA จริง (T048–T049) แล้วเมื่อ 18 ธ.ค. 2026 ใช้ LINE fixtures เป็นขอบเขตทดสอบช่องทาง LINE

- OA และ Messaging API พร้อมสิทธิ์ reply/push และโควตา
- LINE Login และ LIFF ใน provider เดียวกัน ตรวจ subject ตรงบัญชีผู้ส่ง
- HTTPS ที่มือถือภายนอกเข้าถึง webhook, LIFF และลิงก์ TEST โดยไม่เปิดเครื่องมือจำลองผลสู่สาธารณะ

ใช้ fixtures สำหรับช่องทาง LINE ตาม [LINE](https://developers.line.biz/en/docs/messaging-api/verify-webhook-signature/) ห้ามส่งค่าลับผ่านเอกสารและห้ามเปิด Live ดู [ข้อจำกัด Payso](PAYSO_INTEGRATION.md)

## เก็บรักษาข้อมูลและทดสอบกู้คืน

- เจ้าของระบบกำหนดอายุเก็บข้อมูลลูกค้าไว้ **180 วัน** เมื่อ 18 ธันวาคม 2026 ได้แก่ ข้อความแชท คำตอบส่งต่อ และข้อมูลที่อยู่จัดส่ง ให้ผู้ดูแลนับรายการตาม cutoff 180 วันและบันทึกจำนวนกับ correlation ID ของงานโดยไม่บันทึกข้อความลูกค้า; ข้อความในเซสชันที่มีงานส่งต่อยังไม่ปิดให้เก็บต่อจนปิดงาน; order, settlement และ audit เก็บไว้ตามนโยบายข้อพิพาท/บัญชี
- ลบเซสชัน Admin ที่หมดอายุได้ด้วย `DELETE FROM admin_sessions WHERE expires_at < statement_timestamp()` รายการ audit ใช้รหัสอ้างอิงที่แยกจาก session จึงยังตรวจย้อนหลังได้
- ทดสอบการลบข้อความของเซสชันเว็บที่หมดอายุและไม่มีงานส่งต่อค้างในฐานกู้คืนก่อน โดยนับชุดข้อมูลเป้าหมายและตรวจงานส่งต่อทุกสถานะก่อน commit เก็บ audit, order, settlement และข้อมูลที่จำเป็นต่อข้อพิพาทตามนโยบายที่ตกลงแล้ว
- ใช้ `pg_dump --format=custom --file=<archive> <test-database>` และ `pg_restore --exit-on-error --single-transaction --dbname=<isolated-restore-database> <archive>` ตรวจ migration versions, สต็อก และจำนวนรายการบัญชี Admin กับคิวส่งต่อจากฐานกู้คืน จำกัดสิทธิ์เข้าถึง archive เท่ากับฐานต้นทาง
- หาก deployment ผิดปกติ ให้หยุด API และ worker ก่อน ถ้าจะย้อน migration ให้กู้ backup ที่ทำไว้ก่อน deployment ลงฐานใหม่และตรวจยอดชำระกับคิวค้างก่อนสลับ หลีกเลี่ยงการย้อนฐานทับธุรกรรมที่เกิดขึ้นหลัง backup
