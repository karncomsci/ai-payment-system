# AI Payment System

Develop changes on `develop` and merge them into `main` through a pull request.

## ระบบจัดการร้านใน Mock Mode

หลังเริ่ม Docker Compose ให้สร้างบัญชีจากเทอร์มินัลส่วนตัวของผู้ดูแล

```powershell
docker compose exec -T api api --provision-admin owner-demo OWNER
```

คำสั่งจะแสดงรหัสเข้าระบบแบบสุ่มครั้งเดียว เก็บรหัสในตัวจัดการรหัสผ่านและเปิด `/admin` ที่ origin เดียวกับหน้าร้าน ใช้ชื่อบัญชีและรหัสดังกล่าว บัญชีเดิมจะไม่ถูกเขียนทับ จัดการบัญชีผ่านการเข้าถึงฐานข้อมูลแบบผู้ดูแล และปิดบัญชีด้วยการตั้ง `admin_users.enabled = false` เมื่อจำเป็น การปิดบัญชีมีผลต่อเซสชันที่ออกไว้ด้วย

| บทบาท | สิทธิ์ |
| --- | --- |
| `OWNER` | ทุกเมนู รวมประวัติการทำงานและการตั้งค่าผู้ช่วยจำลอง |
| `CATALOG` | แก้สินค้า ราคา สต็อกพร้อมขาย และกฎโปรโมชันหรือค่าจัดส่ง |
| `OPERATIONS` | ดูคำสั่งซื้อและคิวข้อยกเว้น ขอให้ worker ตรวจยอดกับผู้ให้บริการจำลอง และอ่าน `GET /api/v1/admin/operations` |
| `SUPPORT` | รับงานส่งต่อ อ่านบริบทของงานที่รับ ส่งคำตอบและปิดงาน |

worker รายงาน `operations_attention` เมื่อมีการชำระไม่ทราบสถานะ คิวชำระค้าง งานจ่ายล้มเหลว หรือคิวส่งต่อเกินเวลา ข้อมูลสรุปมีเฉพาะจำนวนและเวลาค้าง ประวัติ Admin แสดงรหัสอ้างอิงของรายการสำหรับติดตามย้อนหลัง

## Deploy เว็บเดโมบน Vercel

- ใช้ Vercel Hobby สำหรับเว็บเดโมใน Mock Mode ตั้ง Root Directory ของโปรเจกต์เป็น `apps/web` และเลือก Next.js
- ตั้ง `API_ORIGIN` ฝั่ง Server ใน Vercel ให้ชี้ไปที่ Rust API ผ่าน HTTPS พร้อมรัน worker, MCP และ PostgreSQL ในสภาพแวดล้อมเดียวกันกับ API เพื่อให้สร้างและติดตามคำสั่งซื้อได้
- ตั้ง `WEB_ALLOWED_ORIGIN` และ `MOCK_CHECKOUT_ORIGIN` ฝั่ง Rust เป็น HTTPS origin ของเว็บเดโม เปิด `SESSION_COOKIE_SECURE=true` และคง `PAYMENT_MODE=mock` กับ `PAYMENT_LIVE_ENABLED=false`
- ตรวจ `/api/health/ready` จาก URL ของ Vercel แล้วทดสอบเปิดหน้าร้านและชำระผ่าน Mock Mode ก่อนใช้ลิงก์เดโม
