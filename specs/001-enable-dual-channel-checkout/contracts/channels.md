# Website events, MCP and Stripe boundaries

- Same-origin Website ใช้ HTTP สำหรับการเปลี่ยนข้อมูลผ่าน session/CSRF และ SSE สำหรับ `chat.*`, `order.updated`, `payment.updated` ตามสิทธิ์เจ้าของ เชื่อมใหม่ด้วย cursor และอ่าน REST snapshot เมื่อ event หาย
- `DELETE /api/v1/chat/messages` ตรวจ session/Origin/CSRF แล้วล้าง `chat_messages` และ SSE `message.delta`/`message.completed` เฉพาะเจ้าของใน transaction เดียว โดยไม่เปลี่ยน session cookie ตะกร้า quote order หรือ payment; เรียกซ้ำได้ `{"cleared":true}` และ replay ด้วย `Last-Event-ID` ต้องไม่คืนข้อความที่ล้างแล้ว
- MCP ใช้ stdio ภายใน แยก AI tools และ worker tools เครื่องมือสร้าง payment link/QR ใช้กับ mock worker หลัง commit เท่านั้น ผู้ช่วยอ่านสถานะผ่านเครื่องมือที่ตรวจสิทธิ์ได้
- Stripe.js รับ Session client secret จาก endpoint ที่ตรวจ session/CSRF ของเจ้าของเท่านั้น SDK แสดง form และ confirm ผ่าน iframe หน้า return ขอ Rust ตรวจ Stripe Session ที่ผูกกับ session เดิม
- ใน order integration ให้ Axum รับ webhook จาก raw body ตรวจ Stripe signature และตรวจยอดก่อนใช้ settlement transaction เดิม การกลับจาก checkout ไม่เปลี่ยนสถานะ order เอง
