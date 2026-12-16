# คู่มือตรวจรับเส้นทางซื้อแรก

คู่มือนี้กำหนดวิธีตรวจตาม [แผน](plan.md) หลังจากตั้งโครง Next.js และ Rust workspace แล้ว กรณีซื้อขายด้านล่างจะใช้ตรวจเมื่อพัฒนาบริการตามรายการงานครบ
คำสั่งเป็นสัญญาสำหรับชุดพัฒนา ให้รันจาก root ด้วย Docker Compose, Rust, Node และเบราว์เซอร์ Playwright
เลือก npm และ package-lock.json สำหรับการตั้งต้นหากยังไม่มี lockfile หากมีให้ยึดตัวจัดการตาม lockfile

## เริ่มระบบจำลอง

```powershell
if (-not (Test-Path .env)) { Copy-Item .env.example .env }
# Verify mock-only settings before starting Compose
docker compose up --build --wait
docker compose ps
curl.exe --fail http://127.0.0.1:3000/api/health/ready
```

ตรวจ .env ก่อนเริ่มระบบ ต้องเป็น PAYMENT_MODE=mock, PAYMENT_LIVE_ENABLED=false, LLM_PROVIDER=mock และ LINE_MODE=fixtures
ใช้ข้อมูลตัวอย่าง ไม่มี Payso, LINE หรือ LLM credentials จริง แยกฐานข้อมูลทดสอบจากฐานพัฒนาและ production
ให้ชุดทดสอบหยุดหาก mode หรือฐานข้อมูลผิด ตรวจ readiness ของเว็บ API worker และ Postgres ก่อนทดสอบ
เปิดเว็บตามพอร์ตที่ Compose ประกาศ เริ่มแต่ละกรณีด้วย seed ใหม่ในฐานทดสอบเท่านั้น

ฐานทดสอบเป็นบริการ `test-db` ในเครือข่ายแยกของ Compose เริ่มด้วย `docker compose --profile test up --wait test-db` และตรวจเป้าหมายจาก `TEST_DATABASE_URL` ด้วย `node scripts/require-test-db.mjs` ก่อนรัน integration tests

## ขั้นตรวจหลัก

สั่ง “หาเสื้อดำไซซ์ M” เช็ก 5 ตัวพร้อมขาย เพิ่ม 1 แล้วแก้เป็น 2 ตัว ระบุที่ส่งกรุงเทพฯ
ต้องเห็น 2 × 100 − 20 + 35 = 215 บาท ภาษีรวมแล้ว เทียบกับ amount_minor 21500 THB และเวลาหมดอายุ
พิมพ์ “ยืนยัน” ต้องได้ปุ่ม ไม่มี order หรือ payment จนกดจริง ใช้เครื่องมือจำลองผลเฉพาะผู้ทดสอบที่ยืนยันสิทธิ์ ห้ามมี endpoint สาธารณะให้ mark paid

| ชุด | การตรวจแยกต่อเส้นทาง | ผลเมื่อจำลองสำเร็จ |
|---|---|---|
| W1–W4 Website Payment Link | กด Link เปิดหน้า TEST กลับเว็บและเชื่อม SSE ใหม่ | order เดิมเป็น PAID ขาย 2 พร้อมขาย 3 จอง 0 |
| Q1–Q4 Website PromptPay QR | กด QR ดูภาพ TEST ที่โอนเงินจริงไม่ได้และคำแนะนำบนมือถือ จำลองผลโดยไม่สแกน | สถานะอัปเดตบนเว็บ ยอดขายและสต็อกเท่ากับ W |
| L1–L4 LINE OA Payment Link | แชทส่วนตัว เปิดฟอร์มที่ตรวจเจ้าของ กลับมากด postback รับ URL ในห้องเดิม เปิดบนมือถือ กลับมาถามสถานะ | ได้เลขเดิมและ PAID ในแชท ยอดขายและสต็อกเท่ากับ W |

ทุกเส้นทางเก็บ trace ที่ปกปิดข้อมูลต่อ correlation ID และรุ่นการยืนยัน แสดงลำดับ commit สำเร็จ → MCP tools/call → provider create พร้อมเวลาและจำนวนครั้ง ในกรณีสำเร็จปกติ W และ L ต้องเรียก create_payment_link ครั้งเดียว Q ต้องเรียก create_promptpay_qr ครั้งเดียว อีกวิธีเป็นศูนย์ ก่อน commit และเมื่อ rollback ต้องไม่มีการเรียกสร้างรายการ ตรวจ retry แยกว่ามีรายการฝั่ง provider เพียงหนึ่งต่อ intent
ตรวจ W2 เต็มรูปแบบหลังรวม QR ใน T037 พร้อมรัน Link ซ้ำ ต้องเห็นทั้งสองตัวเลือกก่อนยืนยัน
ทดสอบ E08 ด้วยการส่ง URL เดิมไปเบราว์เซอร์ไร้ session, session ผู้อื่น และผู้ใช้ LINE คนอื่น ต้องไม่เห็นรายละเอียดหรือเปลี่ยนสถานะ เจ้าของเปิดได้เฉพาะลิงก์ปัจจุบันที่ยังใช้ได้
เว็บต้องใช้แป้นพิมพ์ได้ มี focus และประกาศสถานะ ตรวจ 360/390/768/1024/1440 px ทั้งภาษาไทยและอังกฤษ รวม zoom และ mobile keyboard ดูภาพจริงเพื่อยืนยันว่า QR ไม่ถูกตัดและไม่มี horizontal scroll

## ทดสอบกรณีขอบและการกู้คืน

ใช้ [Given/When/Then](spec.md) เป็นเกณฑ์ตัดสิน รันแยกทุกกรณี E01–E22

| กรณี | จัดเหตุการณ์และตรวจผล |
|---|---|
| E01–E02 | ใช้ barrier ปล่อยสอง session ข้ามช่องทางแย่ง 1 ตัว สลับฝ่ายชนะ ผู้แพ้ OUT_OF_STOCK ตรวจ 1 order, 1 reservation, 1 intent, 1 provider create จากนั้นกด quote เดียวพร้อมกันและ reconnect ต้องได้รหัสเดิม |
| E03–E04 | ส่ง batch ที่มี event ซ้ำและใหม่ กดปุ่มเดิมด้วย event ID ใหม่ จำลองส่ง reply ล้มเหลวและ push ชั่วคราวล้มเหลว ลองใหม่ได้ URL เดิมทุกตัวอักษร จำนวน create ไม่เพิ่ม |
| E05–E07 | เลื่อนนาฬิกาถึงเวลา quote หมดอายุ เปลี่ยนรุ่นตะกร้า ราคา ที่อยู่ คูปองและวิธีส่ง ทดลองให้ AI เรียก create โดยตรง ทั้งหมดต้องไม่มีธุรกรรมใหม่จากคำขอผิด |
| E08–E10 | สลับ cookie, SSE cursor, LINE user, token ฟอร์ม, ปลายทางและ postback แก้ยอด/สกุลเงิน ทดสอบลายเซ็นหาย ผิด และเปลี่ยนช่องว่าง raw body หลังลงนาม ต้องไม่มีข้อมูลรั่วหรือเขียนข้อมูลโดยไม่มีสิทธิ์ |
| E11–E12 | บังคับ rollback ก่อน commit ต้องไม่มีงานหรือ MCP จากนั้นหยุด worker หลัง commit และหลังส่งคำขอก่อนเก็บผล กู้คืนด้วย key เดิมและ inquiry ตรวจว่าไม่มี create ซ้ำ สลิปหรือ redirect ไม่เปลี่ยนเป็นจ่ายแล้ว |
| E13–E16 | แข่ง inquiry กับผลซ้ำและ event เก่า ตรวจหนึ่ง settlement และ paid event เดียว ทดสอบจ่ายผิดยอด ล่าช้า ล้มเหลวและหมดอายุ ขอ URL หมดอายุใน LINE ต้องได้สถานะ ไม่มี URL ใหม่ |
| E17–E19 | เปลี่ยน Link ↔ QR ทั้งสองทิศ ยกเลิกเดิมก่อนกดใหม่ซ้ำ ต้องคง order และการจองเดิม มี intent ใหม่เพียงหนึ่ง ตรวจกรณีจ่ายแล้ว ยกเลิกไม่ได้ และผลไม่ชัดว่าห้ามสร้างเพิ่ม |
| E20–E22 | เลื่อนนาฬิกาจาก 14:00 ถึง 14:15 ทำงานซ้ำและ restart ระหว่างทาง ต้องต่อครั้งเดียว ไม่ยืดอายุ artifact หากยัง UNKNOWN ให้ REVIEW_REQUIRED และกักสินค้า ตรวจทั้งข้อยุติสำเร็จและปล่อยคืนครั้งเดียว |

## LINE OA จริง — หลักฐานแยกจาก fixtures

1. ใช้บัญชีทดสอบที่ได้รับอนุญาตเท่านั้น เก็บ secret และ access token ที่ server ตรวจข้อกำหนด LINE ล่าสุดตาม [research](research.md) และตั้งค่า LINE Login/LIFF กับ Messaging API ภายใต้ provider เดียวกันตามแบบ
2. ให้ LINE เข้าถึง webhook ทาง HTTPS ด้วยใบรับรองที่ใช้ได้จริง ให้มือถือเปิดฟอร์มและ Mock Payment Link ผ่าน HTTPS จากเครือข่ายภายนอกได้ ห้ามใช้ localhost หรือเปิด MCP และเครื่องมือจำลองผลสู่สาธารณะ
3. ตรวจ webhook ที่ลงนามถูกต้อง แล้วรัน L1–L4 ทั้งกรณี reply ทันและกรณีตอบสถานะก่อนส่ง push ตามสิทธิ์ ตรวจป้าย TEST เปิดลิงก์บนมือถือ จำลองผลจากฝั่งผู้ทดสอบ แล้วถามสถานะในห้องเดิม
4. บันทึกผลแยกเป็น LINE fixtures และ LINE OA จริง ระบุอุปกรณ์ เวลา correlation ID ภาพปกปิดข้อมูล ผลและเหตุผลที่ข้าม หากไม่มีช่องทางหรือสิทธิ์ให้บันทึกว่ารอตรวจและห้ามนับ Phase 3 ผ่าน

## คำสั่งตรวจเมื่อมีชุดพัฒนา

```powershell
Push-Location backend
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
Pop-Location
Push-Location apps/web
npm ci
npm run typecheck
npm run lint
npm test
npm run build
npm run test:e2e
Pop-Location
docker compose stop
```

ให้ script test:e2e ใช้ Playwright จาก tests/e2e/ ตรวจ dependency และ secret scans ตามเครื่องมือที่ตรึงใน CI
บันทึกผลจริงและรายการข้ามใน docs/PROGRESS.md พร้อมผล SC-001 ถึง SC-005 ห้ามบันทึกค่าลับหรือ URL ที่ใช้ชำระได้
