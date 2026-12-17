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

### เข้าสู่ระบบ Admin ด้วย Google

หลังบ้านรองรับ Google OAuth สำหรับผู้ดูแลที่มีบัญชี Admin อยู่แล้ว โดยผูกอีเมล Google ที่ยืนยันแล้วกับชื่อบัญชีผ่านตัวแปรสภาพแวดล้อมฝั่งเซิร์ฟเวอร์

1. สร้าง OAuth client แบบ Web application ใน Google Cloud Console แล้วเพิ่ม Authorized redirect URI เป็น `https://<โดเมนของคุณ>/api/v1/admin/oauth/google/callback` (หรือถ้าลงทะเบียนเป็น `https://<โดเมนของคุณ>/` ให้ตั้ง `GOOGLE_OAUTH_REDIRECT_URI` เป็น origin นั้น ระบบจะส่งต่อไปยัง callback ให้อัตโนมัติ)
2. ตั้งค่า `GOOGLE_OAUTH_CLIENT_ID`, `GOOGLE_OAUTH_CLIENT_SECRET` และ `GOOGLE_ADMIN_EMAILS` เช่น `owner@gmail.com:admin07` (หลายคนคั่นด้วย `,` รูปแบบ `email:handle`) บน Vercel Production
3. ถ้าไม่ตั้ง `GOOGLE_OAUTH_REDIRECT_URI` ระบบจะใช้ `WEB_ALLOWED_ORIGIN` ต่อด้วย `/api/v1/admin/oauth/google/callback` ให้อัตโนมัติ

เมื่อตั้งค่าครบแล้ว ปุ่ม **เข้าสู่ระบบด้วย Google** ในหน้า `/admin` จะเปิดใช้งาน อีเมลที่ไม่อยู่ในรายการหรือบัญชี Admin ที่ถูกปิดจะเข้าระบบไม่ได้

## Deploy เว็บเดโมบน Vercel

- ใช้ Vercel Hobby และ Neon Free สำหรับเดโม ตั้ง Root Directory เป็นราก repository ให้ `vercel.json` ส่งหน้าเว็บไปที่ Next.js และเส้นทาง `/api` ไปที่ Rust container โดย worker และ MCP ทำงานใน daemon
- เชื่อมฐาน Neon แยกกับโปรเจกต์ ตั้ง `WEB_ALLOWED_ORIGIN` และ `MOCK_CHECKOUT_ORIGIN` เป็น HTTPS origin จริงของเว็บ และสร้าง `APP_CSRF_SECRET` แบบสุ่มให้ API ทุก instance ใช้ค่าเดียวกัน
- ตั้ง `SESSION_COOKIE_SECURE=true`, `SEED_MOCK_CATALOG=true`, `LINE_ROUTES_ENABLED=false`, `PAYMENT_MODE=mock` และ `PAYMENT_LIVE_ENABLED=false` สำหรับเดโม
- Vercel เริ่ม daemon เฉพาะ deployment ในสภาพแวดล้อม Production ส่วนชื่อสภาพแวดล้อมนี้หมายถึงเว็บเดโมบน Vercel การจ่ายเงินอยู่ใน Mock Mode ตรวจ `/api/health/ready` และทั้งสองวิธีจ่ายจำลองหลัง deploy
- Hobby หยุด daemon เมื่อใช้โควตารายเดือนครบ เว็บเดโมตั้ง worker หนึ่ง instance ขนาด 1 GiB [โควตา Vercel Daemons](https://vercel.com/docs/daemons/limits)
