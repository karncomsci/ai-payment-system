# งานวิจัยก่อนเชื่อม Stripe Checkout

- ใช้ Checkout Form ตาม Checkout Studio โดยตรึง `2026-03-25.dahlia` และ `ui_mode=form` ส่ง Session client secret ไป Stripe.js ทางการ การใช้ `payment_method_collection=always` ถูกจำกัดให้โหมด subscription ตามเงื่อนไขงาน ร้านใช้ one-time payment จึงไม่ส่งฟิลด์นี้ [Checkout Session API](https://docs.stripe.com/api/checkout/sessions/create)
- test form ใช้ Price ใน Stripe test account เพื่อพิสูจน์สัญญาแบบฟอร์ม ราคาขายจริงในภายหลังต้องมาจาก order snapshot ซึ่งรวมส่วนลด ค่าจัดส่งและภาษี ตรวจยอด `amount_total` และ `currency` กับ order ก่อนปิดยอด [Stripe fulfillment](https://docs.stripe.com/checkout/fulfillment)
- Session API v1 รองรับ idempotency key และอาจลบ key เมื่ออายุอย่างน้อย 24 ชั่วโมง ห้ามใช้ key เดิมเพื่อคาดเดาผลหลังหมดหน้าต่างนั้น ต้องตรวจ provider reference หรือส่งเจ้าหน้าที่ตรวจ [Idempotent requests](https://docs.stripe.com/api/idempotent_requests)
- Stripe Checkout Session มีช่วงตั้งวันหมดอายุ 30 นาทีถึง 24 ชั่วโมง และ endpoint expire ใช้ได้เมื่อ Session ยัง `open` ตรวจ reservation deadline และผลที่ยังไม่ชัดก่อนปล่อยสต็อก [Create session](https://docs.stripe.com/api/checkout/sessions/create) · [Expire session](https://docs.stripe.com/api/checkout/sessions/expire)
- Stripe รองรับ PromptPay สกุล THB ตามเงื่อนไขบัญชีและวงเงิน การแสดงใน Embedded Form และผลทดสอบของบัญชีร้านยังต้องยืนยัน [PromptPay](https://docs.stripe.com/payments/promptpay)
- ใช้ raw body และ `Stripe-Signature` ใน order integration และกรอง event ที่รับมาแล้ว Stripe return ใช้ดึงสถานะเท่านั้น [Webhook signatures](https://docs.stripe.com/webhooks/signature)
- สำหรับผู้ช่วยให้ตรวจวิธีลงชื่อเข้าใช้แยกจากสิทธิ์นำบัญชี Subscription มาตอบลูกค้า รายละเอียดแต่ละค่ายอยู่ใน [แผน](plan.md)
