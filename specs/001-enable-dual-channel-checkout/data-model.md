# แบบข้อมูลและวงจรธุรกรรม

ใช้ PostgreSQL ร่วมกันทุกช่องทาง ทุกแถวธุรกิจมี primary key, foreign keys, เวลาสร้าง/แก้ไข UTC และ version สำหรับข้อมูลที่เปลี่ยนได้
เงินเป็น BIGINT สตางค์ THB คำนวณด้วย checked i64 ปัดเศษและคิดภาษีตามนโยบายร้าน ห้ามรับยอดจาก client

## ข้อมูลและข้อบังคับ

| กลุ่ม | ข้อมูลและข้อจำกัด |
|---|---|
| addresses, form_grants | owner, cart, purpose, token_hash, expires_at, used_at จำกัดสิทธิ์ตามงาน เก็บข้อมูลส่งเท่าที่จำเป็น แชทเห็นเฉพาะ reference |
| products, variants, inventory | SKU ไม่ซ้ำ หนึ่งแถวต่อ variant มี available, reserved, sold ไม่ติดลบ การจองย้าย available ไป reserved การขายย้าย reserved ไป sold การคืนย้าย reserved ไป available ผลรวมคงเดิมสำหรับทุกการย้าย |
| carts, cart_items | owner, channel, version และ unique(cart, variant) จำนวนบวก คำสั่งจำนวนศูนย์คือลบ ต้องเทียบ expected_version |
| promotions, shipping_rules, quotes, quote_items | เก็บ snapshot แก้ไม่ได้ของ cart/version, owner, channel, version, ที่อยู่และรุ่น, วิธีส่ง, รายการ/จำนวน/ราคาต่อหน่วย, รุ่นกฎ, ส่วนลด ค่าส่ง ภาษี ยอด สกุลเงิน วิธีจ่ายที่เสนอและ expires_at แยกสถานะออกจากเนื้อหา |
| confirmation_actions, consents | action แบบสุ่มเก็บ hash ผูก session, owner, channel, quote/version, method, purpose, generation, expiry และ order เมื่อสลับวิธี consent เก็บ bindings เหล่านี้พร้อมยอด สกุลเงิน เวลากดและ confirmation_ref ไม่ซ้ำ ยอมรับได้ครั้งเดียวต่อ (quote, generation) |
| orders, order_items | unique(quote_id) และ unique(cart_id, cart_version) ป้องกันซื้อ cart รุ่นเดียวจากคนละ quote เก็บ snapshot ที่ชำระและ generation ปัจจุบัน หลังซื้อปิด cart รุ่นนั้น |
| inventory_reservations | unique(order_id, variant_id), qty, state, original_deadline, hold_until, extended_at หนึ่งชุดต่อ order ใช้ร่วมทุกวิธีจ่าย |
| payment_intents, payment_attempts | intent มี unique(consent_id), unique(order_id, generation), unique(idempotency_key), method, mode และ merchant_ref ไม่ซ้ำ attempt ผูก intent_id และ order_id เดียวกัน เก็บ provider_ref ไม่ซ้ำต่อ (provider, mode, provider_ref) เมื่อทราบผล, status, verified_at, artifact และ expiry ดัชนี unique แบบมีเงื่อนไขต่อ order_id สำหรับ CREATED/PENDING/UNKNOWN/REVIEW_REQUIRED |
| payment_events, settlements | unique(provider, mode, event_key) ใช้รหัส event หรือ hash จากข้อมูลอ้างอิงคงที่ เก็บผลตรวจและเหตุผล settlement มี unique(order_id) และ unique(provider, mode, provider_ref) |
| session_events, audit_logs | ลำดับเพิ่มต่อ session แบบ serialize ตอน commit, ชนิด, resource_ref, correlation_id และผลปกปิดข้อมูล ห้ามเก็บ secret, ที่อยู่เต็ม หรือ URL จ่ายใน log |

## พจนานุกรมฟิลด์สำหรับ migrations

ใช้ชื่อเชิงตรรกะ Entity.field ในตารางนี้เป็นจุดอ้างอิงของ T008–T013 ใน tasks.md
รุ่นและลำดับเป็นจำนวนเต็มไม่ติดลบ เวลาเป็น UTC เงินเป็นสตางค์ตามข้อกำหนดข้างต้น

| ฟิลด์ | เงื่อนไข |
|---|---|
| `sessions.last_event_sequence` | bigint ไม่ติดลบ เริ่มจากเลขสูงสุดที่เก็บไว้หรือศูนย์ เพิ่มใน transaction ที่สร้าง event ล้างแชทแล้วไม่ลดเลข (0016) |
| `chat_messages.session`, `chat_messages.client_message_id` | FK ไป session และรหัสข้อความที่ไม่ซ้ำภายใน session |
| `form_grants.purpose`, `form_grants.token_hash`, `form_grants.expires_at`, `form_grants.used_at` | จำกัดกรอกที่อยู่ เก็บ hash ไม่ซ้ำ แลกได้ก่อนหมดอายุและใช้ครั้งเดียว used_at ว่างจนแลกสำเร็จ |
| `variants.SKU`, `inventory.variant` | SKU ไม่ว่างและไม่ซ้ำ FK สินค้าหนึ่งตัวเลือกต่อหนึ่งแถวสต็อก |
| `inventory.available`, `inventory.reserved`, `inventory.sold` | จำนวนเต็มไม่ติดลบ ย้ายระหว่างช่องตามกฎด้านบน |
| `carts.owner`, `carts.channel`, `carts.version`, `cart_items.cart`, `cart_items.variant`, `cart_items.quantity` | ตะกร้าผูกเจ้าของและช่องทาง รุ่นเพิ่มเมื่อแก้ไข FK คู่ cart และ variant ไม่ซ้ำ จำนวนเต็มบวก |
| `quotes.cart`, `quotes.cart_version`, `quotes.owner`, `quotes.channel`, `quotes.version`, `quotes.expires_at` | ตรึง FK ตะกร้า รุ่นตะกร้า เจ้าของ ช่องทาง รุ่น quote และเส้นตายสำหรับการยืนยันครั้งแรก |
| `quotes.address_ref`, `quotes.address_version`, `quotes.shipping_option`, `quotes.rule_version`, `quotes.tax_policy` | อ้างที่อยู่ที่ตรวจเจ้าของแล้ว ตรึงรุ่นที่อยู่ วิธีส่ง รุ่นกฎราคาและนโยบายภาษีที่ใช้คำนวณ |
| `quotes.subtotal_minor`, `quotes.discount_minor`, `quotes.shipping_minor`, `quotes.tax_minor`, `quotes.amount_minor`, `quotes.currency` | จำนวนเงินไม่ติดลบ ยอดสุทธิเท่ากับราคาสินค้าหักส่วนลดบวกค่าส่งและเฉพาะภาษีที่ยังไม่รวม สกุล THB |
| `confirmation_actions.action_hash`, `confirmation_actions.session`, `confirmation_actions.owner`, `confirmation_actions.channel`, `confirmation_actions.quote`, `confirmation_actions.version` | เก็บ hash ของ action_ref ไม่ซ้ำ ผูก session ผู้ซื้อ ช่องทาง และ FK กับรุ่น quote |
| `confirmation_actions.method`, `confirmation_actions.purpose`, `confirmation_actions.generation`, `confirmation_actions.expiry`, `confirmation_actions.order` | วิธีต้องอยู่ใน quote แยกการซื้อครั้งแรกกับเปลี่ยนวิธี รุ่นเพิ่มเมื่อเปลี่ยน กดใหม่ก่อนเส้นตายเท่านั้น FK order จำเป็นเฉพาะเปลี่ยนวิธี |
| `consents.session`, `consents.owner`, `consents.channel`, `consents.quote`, `consents.version`, `consents.method`, `consents.purpose`, `consents.generation`, `consents.expiry`, `consents.order` | สำเนา binding ที่ตรวจแล้ว version คือรุ่น quote และ expiry คือเวลาหมดอายุ action อ้าง order ที่ยืนยันในธุรกรรมเดียว คู่ quote กับ generation ไม่ซ้ำ |
| `consents.confirmation_ref`, `consents.confirmed_at`, `consents.amount_minor`, `consents.currency` | รหัสจาก Backend ไม่ซ้ำ เวลากดที่ตรวจแล้ว ยอดและสกุลเงินตรง snapshot |
| `orders.quote_id`, `orders.cart_id`, `orders.cart_version`, `orders.generation`, `orders.status` | FK quote ไม่ซ้ำ คู่ cart กับรุ่นไม่ซ้ำ ใช้รุ่นชำระปัจจุบันและสถานะตามวงจรด้านล่าง |
| `inventory_reservations.order_id`, `inventory_reservations.variant_id`, `inventory_reservations.qty`, `inventory_reservations.state` | คู่ FK (order_id, variant_id) ไม่ซ้ำ จำนวนเต็มบวก สถานะ HELD ไป CONSUMED หรือ RELEASED เพียงครั้งเดียว |
| `inventory_reservations.original_deadline`, `inventory_reservations.hold_until`, `inventory_reservations.extended_at` | กำหนดแรกคงที่ hold_until เริ่มเท่ากำหนดแรก extended_at ว่างจนต่อครั้งเดียวตามกฎ UNKNOWN |
| `payment_intents.consent_id`, `payment_intents.order_id`, `payment_intents.generation`, `payment_intents.idempotency_key`, `payment_intents.method`, `payment_intents.mode`, `payment_intents.merchant_ref` | FK consent ไม่ซ้ำ คู่ order_id กับรุ่นไม่ซ้ำ idempotency_key (uuid) และ merchant_ref ต่างไม่ซ้ำ วิธีตรง consent โหมด mock (LINK/PromptPay) หรือ stripe_test (Stripe) |
| `payment_attempts.intent_id`, `payment_attempts.order_id`, `payment_attempts.provider`, `payment_attempts.mode`, `payment_attempts.provider_ref` | FK ต้องตรง intent_id และ order_id เดียวกัน provider จำลอง โหมด mock หรือ stripe โหมด stripe_test อ้างอิงว่างได้จนทราบผล แล้วไม่ซ้ำต่อ (provider, mode, provider_ref) |
| `payment_attempts.status`, `payment_attempts.verified_at`, `payment_attempts.artifact`, `payment_attempts.expiry` | สถานะตามวงจรและ unique index ด้านบน เวลาตรวจ artifact และอายุว่างได้จนทราบผล ส่งออกเฉพาะ artifact ที่ยังจ่ายได้ตาม Payment ใน OpenAPI |
| `payment_events.provider`, `payment_events.mode`, `payment_events.event_key`, `settlements.order_id`, `settlements.provider`, `settlements.mode`, `settlements.provider_ref` | กันซ้ำตามชุด provider, mode และ event_key ส่วน settlement ไม่ซ้ำทั้งต่อ order และต่อชุด provider, mode, provider_ref |
| `outbox_jobs.kind`, `outbox_jobs.business_key` | คู่นี้ไม่ซ้ำ แยก create, delivery และ paid ตามหน่วยงานที่ระบุด้านบน |
| `session_events.session_id`, `session_events.sequence`, `session_events.kind`, `session_events.resource_ref`, `session_events.correlation_id`, `audit_logs.correlation_id` | ลำดับเพิ่มและไม่ซ้ำต่อ session_id ชนิดตามสัญญา SSE อ้างทรัพยากรเมื่อเกี่ยวข้อง ใช้ correlation_id เชื่อม audit โดยไม่เก็บค่าลับ; `DELETE /api/v1/chat/messages` ลบ `chat_messages` และ `session_events` ชนิด `message.delta`/`message.completed` เฉพาะ session เจ้าของใน transaction เดียวโดยไม่แตะ cookie/cart/quote/order/payment และ replay ต้องไม่คืนข้อความที่ลบแล้ว |
| `mock_assistant_settings.provider_order`, `mock_assistant_settings.automatic_fallback`, `mock_assistant_settings.provider_models` | provider_order เก็บผู้ช่วยหลักลำดับแรกและผู้ให้บริการที่เหลือเป็นลำดับสำรอง, automatic_fallback ควบคุมการสลับอัตโนมัติ, provider_models (migration 0015) เก็บโมเดลที่เลือกต่อผู้ให้บริการเป็น JSON object ที่มีคีย์ `claude_code`, `codex` และ `google_antigravity` ฝั่ง Rust อนุญาต Codex เฉพาะ `default` และ `gpt-6.3-astra`, normalize ค่าเก่าที่ไม่รองรับเป็น `default`, ตรวจโมเดลก่อนบันทึกและบันทึก audit `assistant.configure_mock`; เมื่อ `codex_agent_enabled=true` ผู้ช่วยหลักต้องเป็น Codex และผู้ให้บริการอื่นเป็น `Unverified` ไม่ถูกนำไปตอบลูกค้าจริง |

## ยืนยันครั้งแรก — FR-001 ถึง FR-008

1. ตรวจ principal และ action ให้ตรงทุก binding ก่อนเปิดเผยผล ล็อก cart และ quote ในลำดับคงที่ เมื่อมี consent เดิมตรงกันให้อ่าน order และ intent เดิมพร้อมสถานะล่าสุดแม้ quote หมดอายุแล้ว ห้ามทำให้ลิงก์เก่ากลับมาใช้ได้ คำขอซ้ำคนละวิธีถูกปฏิเสธ
2. สำหรับการยืนยันใหม่ ตรวจเวลาฐานข้อมูลหลังได้ lock ต้องน้อยกว่า expires_at ตรวจรุ่นที่อยู่และ cart กับกฎราคาปัจจุบันใน transaction เดียว ป้องกันกฎเปลี่ยนระหว่างตรวจด้วยการล็อกรุ่นอ้างอิง หากเปลี่ยนต้องออก quote ใหม่
3. ล็อก inventory เรียง variant_id ให้เหมือนกันทุกเส้นทาง ใช้เงื่อนไข available >= qty ทุกแถว ถ้าขาดแม้รายการเดียว rollback ทั้งชุดและตอบ OUT_OF_STOCK ไม่มีงานสร้าง payment
4. เขียน consent รุ่นแรก, order/items, reservation, intent/key, attempt CREATED และ outbox create พร้อมเปลี่ยน quote จาก QUOTED เป็น CONFIRMED และปิด cart ใน transaction เดียว หากชน unique ให้ rollback แล้วอ่านผลของผู้ชนะเฉพาะคำขอที่ตรงสิทธิ์และ binding มิฉะนั้นตอบ conflict
5. หลัง commit เท่านั้น worker จึง claim งานด้วย FOR UPDATE SKIP LOCKED พร้อม lease สั้น commit ก่อนเรียก MCP ไม่มี network ระหว่างถือ lock บันทึกจุดเริ่มส่งก่อนออกเครือข่าย หาก worker ตายหลังอาจส่งแล้ว ให้ตรวจ merchant_ref เดิมก่อน retry ใช้ key เดิมเมื่อพิสูจน์ว่าปลอดภัย มิฉะนั้น UNKNOWN และส่งตรวจสอบ ห้ามสร้าง intent ใหม่

## เปลี่ยนวิธีบน Website — E17–E19

- ล็อก order ก่อน attempt และ reservation ตรวจเจ้าของ สถานะ PENDING_PAYMENT และ generation ที่ต้องการเปลี่ยน บันทึกคำขอยกเลิกครั้งเดียวต่อ generation ปิดการแสดง artifact ระหว่างรอ ตรวจสถานะและยกเลิกผ่าน adapter นอกธุรกรรม เฉพาะเมื่อรองรับและยืนยันผลได้
- ถ้าจ่ายแล้วให้เข้าสู่การปิดยอด ถ้ายังใช้ได้และยกเลิกไม่สำเร็จให้แจ้งว่าเปลี่ยนไม่ได้ หากผลไม่ชัดส่ง REVIEW_REQUIRED ห้ามรับวิธีใหม่ กรณียกเลิกเพื่อเปลี่ยนวิธีต้องไม่ปล่อย reservation จากผล CANCELLED โดยอัตโนมัติ
- เมื่อยืนยัน CANCELLED แล้ว ออก action ใหม่เฉพาะวิธีอีกแบบ ผูก order เดิม ยอด snapshot เดิมและ generation ถัดไป อายุไม่เกินเวลาจอง กดอีกครั้งจึงล็อกและตรวจซ้ำว่า order ยังรอจ่าย ไม่มีผลสำเร็จ ไม่มี attempt ที่จ่ายได้และการจองยังใช้ได้ บันทึก consent, intent/key, attempt และ outbox ใหม่พร้อมเพิ่ม generation ใน transaction เดียว ห้ามเพิ่ม order หรือจองซ้ำ
- การกด action ใหม่ซ้ำคืนผลรุ่นนั้น การกด action เก่าห้ามยกเลิกรุ่นใหม่หรือส่ง artifact ที่ยกเลิกแล้ว หากไม่กดต่อจนหมดจองต้องตรวจสถานะก่อนคืนสินค้า

## ผลชำระและเวลา — FR-010, E11–E15, E20–E22

- Order เริ่ม PENDING_PAYMENT เปลี่ยนเป็น PAID, CANCELLED หรือ REVIEW_REQUIRED ตามหลักฐาน สถานะหลังจัดส่งอยู่นอกเส้นทางซื้อแรก Payment จาก CREATED ไป PENDING หรือ UNKNOWN และจบด้วย SUCCEEDED, FAILED, EXPIRED, CANCELLED หรือส่ง REVIEW_REQUIRED เมื่อยังพิสูจน์ไม่ได้ สถานะ paid ห้ามถอยหลังจาก event เก่า
- ตรวจหลักฐานที่มาและสอบถามสถานะเมื่อจำเป็นนอก transaction ตรวจ merchant, mode, order, reference, amount, currency และเวลาที่จ่ายจริง การกลับจากหน้าจ่าย สลิปหรือคำกล่าวอ้างใช้เริ่ม inquiry เท่านั้น
- บันทึก event แบบกันซ้ำ ล็อก order → attempt → reservations → inventory เรียง variant ตรวจสถานะอีกครั้ง ผลสำเร็จปกติให้ insert settlement, SUCCEEDED, PAID, เปลี่ยน HELD เป็น CONSUMED และย้ายจำนวนไป sold พร้อม outbox paid ใน transaction เดียว ผลเดิมจาก inquiry และ notification ไม่เพิ่มยอดแม้ event ID ต่างกัน
- จ่ายอีก reference จริง ยอดไม่ตรง จ่ายหลังหมดอายุ หรือจองไม่ครบ ให้บันทึกข้อยกเว้นและแจ้งเจ้าหน้าที่ รักษา PAID เดิมถ้ามี ห้ามส่งสินค้า คืนเงิน หรือหักเพิ่มโดยอัตโนมัติ
- ตั้งกำหนดจองตามอายุรายการ mock ที่กำหนดไว้ ตรวจ expiry ที่ได้กลับมาก่อนเปิดให้จ่าย ห้ามแสดง artifact ที่ใช้ได้นานกว่าการจองโดยไม่มีการคุ้มครอง ที่ deadline ตรวจสถานะอีกครั้ง หากไม่ทราบผลให้เปลี่ยนเป็น UNKNOWN และตั้ง hold_until = original_deadline + 15 นาทีเมื่อ extended_at ยังว่างเท่านั้น ห้ามเลื่อนตามเวลาที่ worker เริ่มทำงาน ห้ามยืดอายุ QR หรือลิงก์
- ระหว่างต่อเวลาให้ inquiry ซ้ำแบบจำกัด เมื่อถึง hold_until โดยยังไม่รู้ผลหรือ worker กลับมาหลังเส้นตาย ให้ส่ง REVIEW_REQUIRED และกัก HELD จนได้ข้อยุติ การคืน HELD → RELEASED ทำครั้งเดียวเมื่อยืนยันว่าไม่มีการชำระและทุกรายการจ่ายต่อไม่ได้ ผลที่มาช้าแต่พิสูจน์ว่าจ่ายทันเวลาจึงปิดยอดตามปกติได้

## Stripe และบัญชีผู้ช่วย

- Stripe test form ใช้ Stripe เป็นที่เก็บ Checkout Session และเชื่อม `client_reference_id` กับ guest session หน้า return อ่านเฉพาะรายการของเจ้าของ ไม่มีผลกับตารางคำสั่งซื้อ
- เมื่อเปิด order integration ให้ `payment_attempts.provider_ref` เก็บ Checkout Session ID และบันทึก PaymentIntent ID เมื่อมีค่า รักษา uniqueness แยก provider/mode มี active attempt เดียวต่อ order ผูก Stripe event ID กับ inbox ที่ตัดซ้ำ และเก็บผล settlement หนึ่งรายการต่อ order
- เพิ่มข้อมูลผู้ให้บริการ AI เฉพาะเมื่อ Admin RBAC พร้อม เก็บ reference ไปยังข้อมูลรับรองฝั่งเซิร์ฟเวอร์พร้อม provider, account, entitlement, วันที่ตรวจและสถานะ เก็บตัวหลักและลำดับสำรองอ้างอิง ID การเชื่อม บันทึก audit โดยไม่เก็บค่าลับ
- `mock_assistant_settings.provider_order` เก็บผู้ช่วยหลักไว้ลำดับแรกและผู้ให้บริการที่เหลือเป็นลำดับสำรอง, `mock_assistant_settings.automatic_fallback` ควบคุมการสลับอัตโนมัติ และ `mock_assistant_settings.provider_models` (migration 0015) เก็บโมเดลที่เลือกต่อผู้ให้บริการเป็น JSON object ที่มีคีย์ `claude_code`, `codex` และ `google_antigravity` ฝั่ง Rust อนุญาต Codex เฉพาะ `default`/`gpt-6.3-astra`, normalize ค่าเก่าเป็น `default`, ตรวจก่อนบันทึกและบันทึก audit `assistant.configure_mock`; สถานะเชื่อมต่อจริงตรวจจาก `codex login status` และเมื่อพร้อมจะล็อกผู้ช่วยหลักเป็น Codex ดูเงื่อนไขสิทธิ์ใน [ADR 03](../../docs/DECISIONS.md) ต้องยืนยันสิทธิ์แยกด้วย `CODEX_AUTOMATION_VERIFIED=true` ก่อนเปิดใช้งาน
