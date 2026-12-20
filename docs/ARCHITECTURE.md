# สถาปัตยกรรมและขอบเขตสิทธิ์

1. Website ส่งคำสั่งผ่าน same-origin API และรับผลผ่าน SSE ส่วน LINE OA ส่ง webhook ที่ตรวจลายเซ็นจาก raw body แล้ว ผ่าน inbox ที่กัน event ซ้ำ ตรวจ LIFF ID token ฝั่ง server สำหรับฟอร์มและการเปิดลิงก์ ลูกค้าแต่ละช่องทางมีเจ้าของคนละขอบเขต
2. Rust Axum สร้างบริบทเจ้าของ ส่งให้ application services ชุดเดียวใน modular monolith คำนวณ THB หน่วยสตางค์บน server เก็บตะกร้า รุ่นราคาและยอดจริงใน PostgreSQL เก็บเวลา UTC แสดง Asia/Bangkok
3. LlmProvider รับเฉพาะบริบทจำเป็น Rust MCP host เรียก rmcp ผ่าน stdio ภายใน ตรวจ schema และสิทธิ์ทั้งค้นหาและเรียกเครื่องมือ AI ไม่เห็นเครื่องมือสร้างเงิน เมื่อขาดการเชื่อมต่ออ่านผลเดิมก่อนทำต่อ
4. หลังคลิกปุ่ม ตรวจเจ้าของและ action ที่บันทึกก่อนตรวจอายุคำขอใหม่ ล็อก quote, cart และ variant ตามลำดับคงที่ ตรวจราคา รุ่น ที่อยู่และวิธีจ่าย บันทึก consent, order, reservation, intent, key และ outbox ใน transaction เดียว ผิดพลาด rollback ทั้งหมด
5. Worker หลัง commit ใช้สิทธิ์แยกผ่าน MCP สร้างรายการตามวิธีที่ยืนยันเท่านั้น เมื่อ timeout ตรวจสอบด้วย reference ก่อน retry การส่ง LINE ซ้ำอ่านลิงก์เดิมเท่านั้น
6. รวม inquiry และ notification ตรวจหลักฐานและยอด ล็อก order แล้วเปลี่ยนเป็น PAID พร้อมย้าย reserved ไป sold และบันทึก outbox ครั้งเดียว หาก UNKNOWN เมื่อครบจอง ต่อ 15 นาทีครั้งเดียวจากกำหนดเดิม แล้วกักไว้ REVIEW_REQUIRED จนมีข้อยุติ
7. Migration ฐานข้อมูลรันด้วย `MIGRATION_DATABASE_URL` (owner) ส่วน API ต่อ runtime ด้วย role `commerce_app` ที่มีเฉพาะสิทธิ์ข้อมูล/sequence/function ไม่มี DDL ตาม `0018_runtime_role.sql`; Next.js และ Caddy ใส่ security headers ชุดเดียวกันให้หน้าเว็บกับ `/api` โดย CSP เปิดเฉพาะ Stripe Checkout Form ทางการเท่าที่จำเป็น

[สัญญาช่องทาง](../specs/001-enable-dual-channel-checkout/contracts/channels.md) · [แบบข้อมูล](../specs/001-enable-dual-channel-checkout/data-model.md)