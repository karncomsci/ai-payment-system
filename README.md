# AI Payment System

Develop changes on `develop` and merge them into `main` through a pull request.

## ระบบจัดการร้านใน Mock Mode

หลังเริ่ม Docker Compose ให้สร้างบัญชีจากเทอร์มินัลส่วนตัวของผู้ดูแล

```powershell
docker compose exec -T api api --provision-admin owner-demo OWNER
```

คำสั่งจะแสดงรหัสผ่านแบบสุ่มครั้งเดียว เก็บรหัสในตัวจัดการรหัสผ่านและเปิด `/admin` ที่ origin เดียวกับหน้าร้าน ใช้ชื่อบัญชีและรหัสดังกล่าว บัญชีเดิมจะไม่ถูกเขียนทับ

สามารถตั้งรหัสผ่านที่จำง่ายสำหรับบัญชีที่มีอยู่ได้ (8–128 ตัวอักษร) ระบบจะเก็บเป็นค่าแฮช PBKDF2-SHA256 พร้อม salt ฝั่งเซิร์ฟเวอร์ ไม่เก็บรหัสผ่านจริง และยกเลิกรหัสแบบสุ่มเดิมของบัญชีนั้น

```powershell
docker compose exec -T api api --set-admin-password admin07 "รหัสผ่านใหม่"
```

จัดการบัญชีผ่านการเข้าถึงฐานข้อมูลแบบผู้ดูแล และปิดบัญชีด้วยการตั้ง `admin_users.enabled = false` เมื่อจำเป็น การปิดบัญชีมีผลต่อเซสชันที่ออกไว้ด้วย

| บทบาท | สิทธิ์ |
| --- | --- |
| `OWNER` | ทุกเมนู รวมประวัติการทำงานและการตั้งค่าผู้ช่วยจำลอง |
| `CATALOG` | แก้สินค้า ราคา สต็อกพร้อมขาย และกฎโปรโมชันหรือค่าจัดส่ง |
| `OPERATIONS` | ดูคำสั่งซื้อและคิวข้อยกเว้น ขอให้ worker ตรวจยอดกับผู้ให้บริการจำลอง และอ่าน `GET /api/v1/admin/operations` |
| `SUPPORT` | รับงานส่งต่อ อ่านบริบทของงานที่รับ ส่งคำตอบและปิดงาน |

worker รายงาน `operations_attention` เมื่อมีการชำระไม่ทราบสถานะ คิวชำระค้าง งานจ่ายล้มเหลว หรือคิวส่งต่อเกินเวลา ข้อมูลสรุปมีเฉพาะจำนวนและเวลาค้าง ประวัติ Admin แสดงรหัสอ้างอิงของรายการสำหรับติดตามย้อนหลัง

### เข้าสู่ระบบ Admin

หน้า `/admin` ใช้ชื่อบัญชีและรหัสผ่านที่กำหนดผ่าน `USER_ADMIN` และ `PASS_ADMIN` ฝั่งเซิร์ฟเวอร์ ไม่ใช้ Google OAuth เมื่อเริ่ม API ระบบจะสร้างบัญชี `OWNER` ตามชื่อนี้หากยังไม่มี และอัปเดตรหัสผ่านให้ตรงกับค่าใน environment (เก็บเป็น hash PBKDF2-SHA256 600,000 รอบ) การตั้งค่าผิดรูปแบบหรือไม่มีสิทธิ์ไม่ทำให้เปิดหน้า Admin ได้ ควรเปลี่ยนรหัสผ่านก่อนใช้งานจริงและไม่เก็บค่าใน Git การเปลี่ยนรหัสผ่านผ่าน `--set-admin-password` จะเพิกถอน admin session เดิมทั้งหมด และระบบไม่รับ credential แบบ token ที่สร้างจาก `--provision-admin` อีกต่อไป (ค่าใหม่ที่แสดงคือรหัสผ่านตั้งต้นสำหรับเข้าสู่ระบบ)

### ผู้ช่วย AI และ Stripe บนเครื่อง local

- Local stack ต้องเปิดที่ HTTPS origin `https://localhost:3443` (`docker compose up --build --wait` มี Caddy ให้แล้ว) เพราะการตรวจ origin ของ Stripe/Mock checkout และ Playwright ผูกกับ HTTPS; API/worker รันด้วย role `commerce_app` สิทธิ์เฉพาะ DML ส่วน migration ใช้ owner ผ่าน `MIGRATION_DATABASE_URL` และ Caddy/Next ส่ง security headers (`CSP`, `HSTS`, `X-Content-Type-Options`, `X-Frame-Options`, `Referrer-Policy`)
- Codex ใช้ได้เมื่อเครื่องที่รัน API ลงชื่อเข้าใช้ Codex CLI ทางการแล้ว (`codex login status` ผ่าน) ตั้ง `CODEX_AGENT_ENABLED=true` ตั้ง `CODEX_AUTOMATION_VERIFIED=true` หลังบันทึกหลักฐานสิทธิ์ใน ADR 03 แล้ว และระบุ `CODEX_BIN` เป็น absolute path ของ binary นั้น API จะรายงาน `codex_available=true` เมื่อผ่านทุกเงื่อนไข เลือกโมเดลได้เฉพาะ `default` (ไม่ส่ง `-m`) และ `gpt-6.3-astra` ค่าเก่าที่ไม่รองรับจะแสดงเป็น `default` ดูเงื่อนไขสิทธิ์ใน [ADR 03](docs/DECISIONS.md) ต้องยืนยันสิทธิ์แยกด้วย `CODEX_AUTOMATION_VERIFIED=true` ก่อนเปิดใช้งาน
- Container ของ API/worker มี Codex CLI 0.178.0 ฝังใน image และ entrypoint (`backend/docker-entrypoint.sh`) อ่าน `CODEX_AUTH_JSON_B64` (base64 ของ `~/.codex/auth.json` จากการ login ทางการของ Admin ด้วย `codex login` บนเครื่องตัวเอง) ไปเขียน `$CODEX_HOME/auth.json` สิทธิ์ 0600 ทุกครั้งที่ container เริ่ม; compose ไม่ส่ง `CODEX_BIN` จาก host เข้า container (ใช้ `/usr/local/bin/codex` ใน image เสมอ) ส่วน `CODEX_BIN` ใน `.env` มีผลเฉพาะรัน API บนเครื่อง; Codex ถูกบังคับให้ใช้ `--sandbox read-only` เสมอ ไม่มีตัวเลือก `danger-full-access` และ API ตั้ง process เป็น non-dumpable บน Linux เพื่อลดการอ่าน environment ผ่าน `/proc`; บน Vercel Production ตั้ง `CODEX_AGENT_ENABLED=true`, `CODEX_AUTOMATION_VERIFIED=true` และ `CODEX_AUTH_JSON_B64` เป็น Secret (ไม่เก็บใน Git) แล้ว deploy ใหม่ หาก sandbox ไม่พร้อมใช้งาน Codex จะคงสถานะ unavailable Token ของบัญชี Admin มีวันหมดอายุและ Codex CLI จะต่ออายุให้เองระหว่าง container ทำงาน แต่ container ใหม่เริ่มจาก secret เดิมเสมอ หาก refresh token ถูกยกเลิกหรือเปลี่ยนบัญชี ให้ `codex login` ใหม่แล้วอัปเดต secret
- เมื่อ Codex พร้อมใช้งาน ผู้ช่วยหลักต้องเป็น Codex และระบบจะไม่นำ Claude Code หรือ Google Antigravity ไปตอบลูกค้าจริง หน้าตั้งค่าจะแสดง `UNVERIFIED` พร้อมเหตุผลและปิดตัวเลือกไว้ (Claude Code จำกัดตามข้อกำหนดผู้ให้บริการ และ Google Antigravity ยังไม่มี integration/หลักฐานสิทธิ์) ไม่มี API key หรือ API credits เป็นทางสำรอง
- Stripe order workflow ใช้ test keys และ Price ID จากบัญชีเดียวกัน ตั้ง `STRIPE_CHECKOUT_TEST_ENABLED=true`, `STRIPE_ORDER_TEST_ENABLED=true`, `STRIPE_PUBLISHABLE_KEY`, `STRIPE_SECRET_KEY` และเริ่ม worker ควบคู่ API เพื่อสร้าง/ตรวจ Checkout Session หลัง commit; การเปิด Live ต้องผ่านการอนุมัติแยก

## Deploy เว็บเดโมบน Vercel

- ใช้ Vercel Hobby และ Neon Free สำหรับเดโม ตั้ง Root Directory เป็นราก repository ให้ `vercel.json` ส่งหน้าเว็บไปที่ Next.js และเส้นทาง `/api` ไปที่ Rust container โดย worker และ MCP ทำงานใน daemon
- เชื่อมฐาน Neon แยกกับโปรเจกต์ ตั้ง `WEB_ALLOWED_ORIGIN` และ `MOCK_CHECKOUT_ORIGIN` เป็น HTTPS origin จริงของเว็บ และสร้าง `APP_CSRF_SECRET` แบบสุ่มให้ API ทุก instance ใช้ค่าเดียวกัน
- ตั้ง `SESSION_COOKIE_SECURE=true`, `SEED_MOCK_CATALOG=true`, `LINE_ROUTES_ENABLED=false`, `PAYMENT_MODE=mock` และ `PAYMENT_LIVE_ENABLED=false` สำหรับเดโม
- Vercel เริ่ม daemon เฉพาะ deployment ในสภาพแวดล้อม Production ส่วนชื่อสภาพแวดล้อมนี้หมายถึงเว็บเดโมบน Vercel การจ่ายเงินอยู่ใน Mock Mode ตรวจ `/api/health/ready` และทั้งสองวิธีจ่ายจำลองหลัง deploy
- Hobby หยุด daemon เมื่อใช้โควตารายเดือนครบ เว็บเดโมตั้ง worker หนึ่ง instance ขนาด 1 GiB [โควตา Vercel Daemons](https://vercel.com/docs/daemons/limits)
