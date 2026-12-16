# Phase 0 — ผลการออกแบบและรายการตรวจสอบแหล่งข้อมูล

ฐานตัดสินใจ 2026-12-16 ใช้ [ข้อกำหนดหลัก](../../spec.md) ข้อ 4–9, 11, 14–15 และ [คำตอบ Clarify](spec.md#clarifications)
การเชื่อมต่อเอกสารภายนอกจากเครื่องนี้ล้มเหลว ตารางนี้ระบุแหล่งทางการสำหรับตรวจซ้ำก่อนลงมือเชื่อมต่อ ยังไม่ได้ยืนยันเวอร์ชันหรือทดสอบกับบริการจริง

| การตัดสินใจ | เหตุผลและทางเลือกที่พิจารณา | เอกสารสำหรับตรวจ |
|---|---|---|
| Next.js App Router, TypeScript strict, Tailwind ใช้ Server Components สำหรับโครงร้านและ Client Components สำหรับแชท ตะกร้าและชำระ | ลดข้อมูลส่วนตัวใน HTML ที่ cache ได้ ให้ Rust ถือกฎเพียงจุดเดียว การสร้าง API ธุรกิจใน Next.js จะทำให้ LINE ต้องพึ่งเว็บ | [Next.js](https://nextjs.org/docs/app/getting-started/server-and-client-components), [TypeScript](https://www.typescriptlang.org/tsconfig/strict.html), [Tailwind](https://tailwindcss.com/docs/installation/framework-guides/nextjs) |
| POST คำสั่งแยกจาก GET SSE ของ Axum/Tokio | ข้อมูลไหลจากเซิร์ฟเวอร์ทางเดียวหลังส่งคำสั่ง เปิดใหม่ได้โดยไม่ส่งคำสั่งซ้ำ WebSocket ต้องดูแลการเชื่อมต่อเพิ่ม | [Axum](https://docs.rs/axum/latest/axum/response/sse/), [SSE](https://html.spec.whatwg.org/multipage/server-sent-events.html) |
| SQLx ใช้ PostgreSQL transaction, unique constraint, row lock และ outbox | ครอบคลุมหลาย process และกู้คืนหลังหยุดทำงานได้ ล็อกในหน่วยความจำไม่ครอบคลุมสองช่องทาง ไม่ต้องเพิ่ม Redis | [PostgreSQL](https://www.postgresql.org/docs/current/explicit-locking.html), [SQLx](https://docs.rs/sqlx/latest/sqlx/struct.Transaction.html) |
| Rust rmcp ผ่าน stdio ภายในเครื่อง | ตรวจ protocol จริงโดยไม่เปิดพอร์ตเครื่องมือสู่สาธารณะ การเรียก REST ธรรมดาไม่ทดสอบ MCP | [Rust SDK](https://github.com/modelcontextprotocol/rust-sdk), [MCP](https://modelcontextprotocol.io/specification/) |
| ตรวจลายเซ็นก่อนอ่าน JSON เก็บเหตุการณ์ก่อนตอบกลับ ใช้ reply เมื่อทันและ push ตามสิทธิ์ | การแปลง JSON เปลี่ยนไบต์ได้ การรอ LLM ระหว่างรับ webhook เสี่ยง timeout และรับซ้ำ | [ลายเซ็น](https://developers.line.biz/en/docs/messaging-api/verify-webhook-signature/), [การรับ](https://developers.line.biz/en/docs/messaging-api/receiving-messages/), [Messaging API](https://developers.line.biz/en/reference/messaging-api/), [retry](https://developers.line.biz/en/docs/messaging-api/retrying-api-request/) |
| ใช้ LINE Login ผ่าน LIFF เพื่อยืนยันเจ้าของฟอร์มที่อยู่บนมือถือ | ลิงก์ที่ส่งต่อได้เพียงอย่างเดียวพิสูจน์เจ้าของไม่ได้ ต้องเตรียม LINE Login ภายใต้ provider เดียวกับ Messaging API และทดสอบเทียบ subject จริง | [LIFF](https://developers.line.biz/en/docs/liff/using-user-profile/), [การตรวจ ID token](https://developers.line.biz/en/reference/line-login/#verify-id-token) |
| ใช้ MockPaymentProvider และ deterministic LLM | จำลองผลล่าช้าและซ้ำได้โดยไม่ใช้เงินจริง แยก contract test ของ Payso ไว้ Phase 5 | [Payso](https://api-docs.payso.co/docs/api/overviews), [Inquiry](https://api-docs.payso.co/docs/api/payment-features/inquiry-api/) |

## สิ่งที่ต้องยืนยันก่อนใช้ภายนอก

1. ก่อนสร้าง manifests ตรวจ Node/Next/React/TS, Rust MSRV, Axum/Tokio/SQLx, PostgreSQL, rmcp และเวอร์ชันโปรโตคอลที่เจรจาได้จริง บันทึกเวอร์ชัน แหล่ง วันที่และผล smoke test ใน docs/DECISIONS.md แล้วตรึงด้วย lockfiles และ image versions ห้ามใช้ latest โดยปริยาย
2. ก่อนทดสอบ LINE จริง ตรวจรูปแบบ event, postback, อายุและสิทธิ์ replyToken, push eligibility, retry key, โควตา และวิธียืนยัน ID token จากเอกสารล่าสุดกับช่องทางที่ได้รับอนุญาต ข้อเสนอใน [สัญญาช่องทาง](contracts/channels.md) เป็นข้อกำหนดออกแบบ ตรวจด้วย fixtures ได้ทันทีเมื่อมีระบบ
3. Payso ทุก capability ยัง UNVERIFIED ปิด Sandbox และ Live จนมีหลักฐานตามข้อ 8, 11, 14 ใน docs/PAYSO_INTEGRATION.md และการเปิด Live ต้องได้รับอนุมัติแยกจากเจ้าของระบบ ห้ามตีความผล mock เป็นหลักฐานรับเงินจริง
