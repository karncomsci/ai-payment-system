# สัญญาการสื่อสารระหว่างช่องทาง

ใช้ร่วมกับ [OpenAPI](openapi.yaml) และ [ข้อบังคับข้อมูล](../data-model.md) ส่วน LINE เป็นแบบที่ต้องเทียบกับเอกสารทางการก่อนเชื่อมบัญชีจริง

## Website และ SSE

- Axum ออก session cookie แบบ HttpOnly, SameSite=Lax, Secure บน HTTPS ตรวจ Origin และ X-CSRF-Token สำหรับคำสั่งที่ใช้ cookie ยกเว้นเริ่ม session ซึ่งตรวจ Origin และหมุน session เอง ใช้ same-origin และ no-store กับข้อมูลส่วนตัว จำกัดขนาดข้อความและอัตราต่อ IP/session/user ปิดการ buffer สำหรับ SSE
- GET /api/v1/events ใช้ EventSource ที่แนบ cookie เดิม ตรวจ session เมื่อเชื่อมต่อและก่อนส่งข้อมูลเฉพาะเจ้าของ ยุติเมื่อหมดสิทธิ์ ส่ง keepalive ระหว่างรอ กำหนด id เป็น cursor ของ session, event เป็นชนิด และ data เป็น JSON เช่น

```text
id: 42
event: payment.status
data: {"order_id":"ord-1","status":"PENDING","amount_minor":21500,"currency":"THB","mode":"mock","correlation_id":"c42"}

```

| event | ข้อมูลขั้นต่ำและการแสดงผล |
|---|---|
| message.delta, message.completed | message_id, text ส่วนย่อยหรือฉบับเต็ม escape ข้อความ ห้ามฝัง HTML |
| product.cards, cart.updated | ข้อมูลสินค้า/ตัวเลือกจาก catalog หรือ cart_id, version, items |
| quote.ready, confirmation.required | quote snapshot, วิธีที่เลือกได้และ action_ref ต่อวิธี สร้างปุ่มจากข้อมูล server |
| payment.created, payment.status, order.updated | order_id และสถานะที่ commit แล้ว อ้างข้อมูลล่าสุดตาม Payment ใน OpenAPI แสดง TEST เสมอ |
| error | code, message, retryable, correlation_id ไม่มี stack trace |

เมื่อเชื่อมใหม่ใช้ Last-Event-ID ตรวจ cursor ใน session เดิม replay ตามลำดับและตัด id ซ้ำ
กรณี cursor เก่าเกินช่วงเก็บ ให้โหลด cart, chat และ order/payment ใหม่จาก snapshot ห้ามส่ง POST ซ้ำ
เก็บข้อความสมบูรณ์เพื่อทดแทน delta ที่หาย ตรวจสิทธิ์และอ่านสถานะปัจจุบันก่อนคืน artifact ทุกครั้ง ไม่ replay URL เก่าหลังสลับวิธี
หาก SSE ขาดให้ใช้ GET สถานะเป็น fallback

## สิทธิ์เปิด Mock Payment Link (E08)

- หน้า checkout ต้องไม่แสดงข้อมูลก่อนตรวจเจ้าของสำเร็จ ห้ามใช้ URL หรือ reference อย่างเดียวเป็นสิทธิ์ ปิด cache และ referrer ไม่เก็บ URL หรือ token ใน log
- Website ใช้ GET /api/v1/orders/{order_id}/payment ด้วย session เจ้าของเดิม Backend ตรวจสิทธิ์ระดับ order ก่อนคืนข้อมูล หน้าเว็บต้องเทียบ URL กับ checkout_url ปัจจุบันก่อนแสดง หากไม่มี session ให้กลับไปช่องทางเดิม
- LINE เปิดผ่าน LIFF ส่ง checkout_ref ไป POST /api/v1/line/mock-checkout พร้อม LINE ID token ใน Authorization Bearer ผ่าน HTTPS ตรวจ Origin และ token ตามเกณฑ์ฟอร์มด้านล่าง เทียบ sub กับเจ้าของ order จาก OA ที่กำหนด สิทธิ์เปิดลิงก์แยกจาก form_grant ที่ใช้ไปแล้ว หากยืนยันตัวตนไม่ได้ให้กลับเข้าแชทเดิม
- ทั้งคู่ต้องเป็น mock, LINK, PENDING ของ generation ปัจจุบัน ตรวจอายุและ HTTPS host allowlist ฝั่ง server ก่อนส่ง URL ปฏิเสธลิงก์หมดอายุหรือยกเลิก การเปิดหน้าไม่สร้างรายการหรือเปลี่ยนสถานะชำระ
- Payment ที่ PENDING ต้องมี checkout_url หรือ qr_ref อย่างเดียวตามวิธี สถานะอื่นห้ามส่งทั้งสองช่อง ระหว่างยกเลิกซ่อน artifact เก่าและให้ GET payment ตอบ 409 จนทราบผล อ่าน changeStatus แทน เมื่อ AWAITING_CONFIRMATION ต้องมี action กับ expires_at ที่ยังใช้ได้เท่านั้น
- SSE ส่งสถานะย่อได้ตามตัวอย่างด้านบน เมื่อจะเปิดวิธีจ่ายให้อ่าน Payment เต็มจาก Backend ใหม่เสมอ

## LINE Messaging API

### รับ webhook

1. POST /api/v1/line/webhook รับ raw bytes ที่จำกัดขนาด ปิด middleware ที่เปลี่ยนเนื้อหา เลือก channel secret จากการตั้งค่าปลายทางฝั่ง server
2. อ่าน X-Line-Signature เพียงค่าเดียว ถอด Base64 แบบเคร่งครัด ตรวจด้วย HMAC-SHA256(key = channel secret, message = raw body bytes) เปรียบเทียบ MAC แบบ constant time ก่อน parse JSON ห้าม trim หรือ serialize ใหม่ ขาด ผิดรูป หรือไม่ตรงให้ตอบ 401 ไม่มีผลข้างเคียง
3. หลังตรวจลายเซ็นจึง parse และเทียบ destination กับ OA ที่ตั้งไว้ ปฏิเสธปลายทางผิด รับคำสั่งซื้อเฉพาะ source.type=user ที่มี source.userId แยกแต่ละ event ใน batch ไม่ซื้อในกลุ่ม ตอบ 2xx สำหรับ events ว่างที่ตรวจผ่าน
4. บันทึก inbox ต่อ (destination, webhookEventId) และงานประมวลผลแบบ atomic ก่อนตอบ 2xx เหตุการณ์ซ้ำตอบสำเร็จโดยไม่สร้างงานเพิ่ม ไม่ใช้ isRedelivery เป็นตัวตัดสิน หากบันทึกไม่ได้ตอบ 5xx เพื่อให้ส่งซ้ำได้ เก็บ replyToken เท่าที่จำเป็นแบบเข้ารหัสและลบเมื่อใช้หรือหมดอายุ
5. งาน inbox ตรวจสิทธิ์อีกครั้ง ล็อกตาม session สำหรับคำสั่งแก้ตะกร้า ใช้ event ID เป็นรหัสคำสั่งซ้ำและบันทึกผลพร้อมการเปลี่ยนข้อมูล การรับ event ใหม่จากการกดปุ่มเดิมต้องผ่านตัวกันซ้ำระดับ consent ด้วย

### ฟอร์มที่อยู่และปุ่มยืนยัน

- ส่ง URL อายุสั้นแบบใช้ครั้งเดียวในแชทส่วนตัว เก็บ grant ผูกกับ user, channel, cart/version และ purpose ฟอร์ม LIFF ต้องให้ server ตรวจ LINE ID token ผ่านวิธีที่ LINE รองรับ ตรวจ issuer, audience ของ LINE Login channel, expiry และ sub ตรงกับ sender ของ webhook ที่ตรวจแล้ว ใช้ provider เดียวกัน ตรวจ nonce เมื่อ flow ออก nonce ห้ามเชื่อ profile ที่ client ส่งมา
- แลก grant ครั้งเดียวเป็น session เฉพาะกรอกที่อยู่ ผูก cart_id และ cart_version จาก grant คืน cart_id กับ csrf_token ให้ฟอร์ม ส่ง cart_id เดิมใน POST /addresses และให้ Backend ปฏิเสธหากไม่ตรงกับ session หรือรุ่นตะกร้าปัจจุบันเปลี่ยน ตรวจเจ้าของ อายุและ CSRF ตอนบันทึก ห้ามใช้ URL อย่างเดียวเข้าถึงข้อมูล ไม่แสดงที่อยู่ใน log หรือ AI context ส่ง address_ref กลับเข้าสู่ตะกร้า LINE เดิม สร้าง quote และขอยืนยันในห้องเดิม
- postback.data ส่งเฉพาะ action_ref แบบสุ่มที่ server ออก ตรวจคู่ destination และ userId, session, channel, quote_id/version, cart version, method=LINK, purpose และวันหมดอายุของการกดครั้งแรก เทียบยอดและสกุลเงินจาก snapshot ห้ามเชื่อข้อมูลราคาใน postback หรือรับ confirmation_ref แทนตัวตน ตรวจการกดซ้ำตาม [ขั้นยืนยัน](../data-model.md) ก่อนสร้างรายการ
- ข้อความทั่วไปหรือคำว่า “ยืนยัน” ไม่มีสิทธิ์ออก consent การส่งซ้ำโดยคนอื่นต้องถูกปฏิเสธแม้ action ถูกต้อง

### แยก reply/push ออกจากการชำระ

| เหตุการณ์ | งานที่ทำได้ |
|---|---|
| ลิงก์พร้อมและ replyToken ยังใช้ได้ | จองสิทธิ์ใช้ token ครั้งเดียว ส่ง reply พร้อม TEST, order, ยอด, สถานะ และ URL จากผลที่ตรวจแล้ว |
| งานใช้เวลานาน | reply สถานะที่ทราบก่อน จากนั้น push เมื่อพร้อมหากผู้รับมีสิทธิ์และโควตาเพียงพอ หากส่งไม่ได้ให้ผู้ใช้ถามสถานะในแชทเดิม |
| ส่งล้มเหลวหรือ timeout | แยก delivery_id และผลส่งจาก payment attempt ห้ามใช้ replyToken ซ้ำ ใช้ push เมื่ออนุญาตและตรวจสถานะล่าสุดแล้ว จำกัด retry ด้วย backoff เฉพาะข้อผิดพลาดชั่วคราว ใช้ X-Line-Retry-Key เดิมกับ push เดิมและ payload เดิมเมื่อรองรับ หยุดเมื่อ payload ล้าสมัย ไม่ถือว่าได้รับข้อความเพียงเพราะ API รับคำขอ |
| ขอรับอีกครั้งหรือส่งซ้ำ | ตรวจผู้รับและสถานะใหม่ทุกครั้ง ยัง pending และลิงก์ใช้ได้ให้ส่ง URL เดิมทุกตัวอักษร หากหมดอายุแจ้งเลข order และสถานะโดยไม่ส่ง URL ถ้าจ่ายแล้วแสดงผล ถ้า UNKNOWN ให้ inquiry และห้ามชวนจ่ายใหม่ |

งานส่งข้อความมีสิทธิ์อ่านข้อมูลที่อนุญาตและบันทึกผลส่งเท่านั้น ไม่มีสิทธิ์เรียก create payment, เปลี่ยนสถานะเงิน หรือจองสินค้า
ปกปิด channel secret, access token, replyToken, ID token, raw body, ข้อมูลส่วนตัวและลิงก์จาก logs

## MCP ภายใน

Rust host เริ่ม rmcp server ผ่าน stdio ในขอบเขตบริการ บันทึก protocol version ที่ตกลงกันระหว่าง initialize แล้วทำ tools/list และ tools/call จริง
แยก host context สำหรับ AI กับ payment worker จำกัดเครื่องมือทั้งตอน discovery และ execution ยืนยันสิทธิ์ที่ server จากบริบทบริการและคำสั่งที่ผูก principal ไว้โดย host ห้ามให้โมเดลส่ง owner หรือเลือก service identity
ตรวจ JSON Schema input/output, ID, enum และช่วงจำนวนทุกครั้ง คำขอผิดปฏิเสธก่อนมีผลข้างเคียง

| ผู้เรียก | เครื่องมือและข้อมูล | ผล |
|---|---|---|
| AI ตามสิทธิ์เจ้าของ | search_products(query), get_product_details(product_id), check_inventory(variant_id, quantity) | สินค้าและสต็อกพร้อมเวลาที่ตรวจ ไม่จอง |
| AI ตามเจตนาที่ชัดเจน | get_cart(), update_cart(variant_id, quantity, expected_version), quote_checkout(cart_id, cart_version, address_ref, shipping_option, coupon?) | ตะกร้าหรือ quote ที่คำนวณใหม่ ออกได้เฉพาะปุ่มขอยืนยัน |
| เจ้าของผ่าน host | get_order(order_id), get_payment_status(payment_attempt_id) | สถานะที่ตรวจสิทธิ์แล้วและเวลาที่ตรวจ |
| payment worker เท่านั้น | create_payment_link(order_id, confirmation_ref) หรือ create_promptpay_qr(order_id, confirmation_ref) | payment_attempt_id, status, amount_minor, currency, mode, expires_at เมื่อทราบ และ checkout_url หรือ qr_ref เฉพาะวิธีที่พร้อมใช้ |

ก่อนสร้าง ตรวจ service identity, owner, channel, quote, order, generation, intent และ method ตาม consent ที่บันทึกแล้ว ใช้ reference และยอดจาก order
ตรวจชนิด artifact, จำนวนเงิน, reference และ HTTPS host allowlist สำหรับลิงก์ที่ส่งถึงมือถือ ใช้ QR จำลองโอนเงินไม่ได้
จำกัดจำนวนครั้งและเวลาต่อ turn เครื่องมืออ่านลองซ้ำได้แบบจำกัด การเขียนไม่ทราบผลต้องตรวจรายการเดิมก่อน ห้ามเปิด mark-paid หรือส่ง secrets ให้โมเดล
