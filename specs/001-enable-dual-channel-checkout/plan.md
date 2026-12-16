# Implementation Plan: เส้นทางซื้อแรกผ่าน Website และ LINE OA

**Branch** `001-enable-dual-channel-checkout` | **Date** 2026-12-16 | **Spec** [Feature หลัง Clarify](spec.md)

**Input** [spec.md 1.1](../../spec.md) และ [Constitution 1.0.0](../../.specify/memory/constitution.md)

## Summary

ส่งมอบ Website Payment Link, Website PromptPay QR และ LINE OA Payment Link พร้อมกันใน Mock Mode
ตัวรับคำสั่งทั้งสองช่องทางแปลงข้อมูลเป็นบริบทเจ้าของที่ตรวจแล้ว ส่งเข้า Rust application services ชุดเดียว
การยืนยันสำเร็จต้องได้ order เดียวแม้ลูกค้ากดพร้อมกัน การส่งข้อความและการสร้างรายการชำระใช้คนละงาน

## การสลับผู้ช่วย

T001 กำหนดวิธีส่งต่องานระหว่าง Claude Code, Codex และ Gemini CLI ผ่านไฟล์กลาง T003 ตรวจสิทธิ์แยกงานพัฒนากับงานขาย T020 ทดสอบสลับผ่าน LlmProvider จำลองระดับบริการด้วยบริบท WEB และ LINE แล้วตรวจทั้งเส้นทางใน T032, T037 และ T047 โดยใช้ MCP host เดิม Phase 4 เพิ่มตัวเลือก Admin ตาม [แผนงาน](../phase-4-5.md) ช่องทางจริงที่ไม่มีหลักฐานให้ปิดต่อไป

MCP ภายในใช้สัญญากลางตาม channels.md ทดสอบ client ภายนอกกับข้อมูลจำลองและสิทธิ์ AI ในเครื่องเท่านั้น บันทึกเวอร์ชันและ transport แยกจากผล Rust host ห้ามอ้างว่าผ่านทุก client จากผลของ host ตัวเดียว

## Technical Context

| หัวข้อ | ขอบเขต |
|---|---|
| Language/Version | TypeScript strict, Rust stable ตรวจและตรึงเวอร์ชันตาม [research](research.md) ก่อนสร้าง manifests |
| Primary Dependencies | Next.js App Router, Tailwind, Axum, Tokio, Serde, SQLx, Reqwest, tracing, rmcp และ LINE Messaging API |
| Storage | PostgreSQL สำหรับข้อมูลธุรกิจ เหตุการณ์ งานค้างและประวัติการตรวจสอบ เก็บ UTC แสดง Asia/Bangkok |
| Testing | Rust unit/integration, PostgreSQL แยกสำหรับทดสอบ, MCP protocol, LINE fixtures, Playwright และมือถือกับ LINE OA จริง |
| Target Platform | เว็บมือถือและเดสก์ท็อป, LINE ส่วนตัว, Docker Compose บนเครื่องพัฒนา |
| Project Type | Monorepo, Rust modular monolith พร้อม worker และ MCP server ภายใน |
| Performance Goals | ตอบรับ webhook หลังบันทึกถาวรโดยไม่รอ AI หรือ provider ส่ง SSE ระหว่างสร้างคำตอบ วัดเวลาเริ่มตอบ เวลา commit และอายุงานค้างแยกกัน |
| Constraints | ไม่มี network I/O ในธุรกรรมฐานข้อมูล ใช้ mock ทั้งการพัฒนาและทดสอบ ห้ามเก็บ secret ใน client, prompt, tool, Git หรือ log |
| Scale/Scope | ร้านเดียว THB guest checkout ไทย/อังกฤษ 3 เส้นทาง 34 สถานการณ์ ไม่รวมการเชื่อมบัญชีข้ามช่องทาง หน้าผู้ดูแล Phase 4 หรือ Payso จริง |

## Constitution Check

ผ่านในระดับแบบออกแบบทั้งก่อนและหลังออกแบบ ต้องพิสูจน์การทำงานจริงตาม [quickstart](quickstart.md) ก่อนตรวจรับ

| หลัก | ก่อน Phase 0 | หลัง Phase 1 และหลักฐานที่จะตรวจ |
|---|---|---|
| I บริการร่วม | ผ่าน • ใช้ Rust ชุดเดียว | ผ่าน • W1–W4, Q1–Q4, L1–L4 ยอด 215 บาทเท่ากัน และ E01 แย่งสต็อกเดียวกัน |
| II สิทธิ์ | ผ่าน • ตรวจเจ้าของทุกครั้ง | ผ่าน • [สัญญาช่องทาง](contracts/channels.md) แยก session ลายเซ็นและ postback ทดสอบ E08–E10 |
| III การยืนยัน | ผ่าน • ต้องกดปุ่ม | ผ่าน • [แบบข้อมูล](data-model.md) บังคับ unique และ rollback ทดสอบ E01–E07 |
| IV Backend เรียก MCP | ผ่าน • หลัง commit เท่านั้น | ผ่าน • แยกสิทธิ์และงานส่งข้อความ ทดสอบ E02–E04, E11, E16–E19 |
| V ตรวจผลครั้งเดียว | ผ่าน • ตรวจหลักฐานและยอดจอง | ผ่าน • ธุรกรรมปิดยอดเดียว E12–E15 และ E20–E22 |
| Mock และการส่งมอบ | ผ่าน • ปิด Live | ผ่าน • แยกหลักฐาน fixtures กับมือถือจริง รอตรวจจริงหากขาดสิทธิ์ |

## Project Structure

### Documentation (this feature)

- [research.md](research.md) เหตุผล ทางเลือก และรายการตรวจเอกสารภายนอก
- [data-model.md](data-model.md) ข้อมูลภายใต้การล็อก ข้อจำกัดและการกู้คืน
- [contracts/openapi.yaml](contracts/openapi.yaml) HTTP ที่เสนอ และ [contracts/channels.md](contracts/channels.md) SSE, LINE, MCP
- [quickstart.md](quickstart.md) ขั้นตรวจรับและผลที่คาดหวัง

### Source Code (repository root)

โครงสร้างเป้าหมายเมื่อเริ่มพัฒนา

```text
apps/web/                      App Router, UI, form, SSE client
backend/crates/
  domain/                      money, inventory, order and payment states
  application/                 cart, quote, checkout, inventory, orders, payments
  infrastructure/              SQLx, mock provider, LINE client
  api/                         Axum HTTP, SSE, LINE ingress
  ai-orchestrator/             context, policy, LLM, MCP host
  worker/                      inbox, payment, reconciliation, delivery
  mcp-server/                  rmcp binary using application services
backend/migrations/            constraints, schema, seed
prompts/                       sales-agent.system.md and tool policies
contracts/                     published OpenAPI
tests/e2e/                     browser and LINE fixtures
```

**Structure Decision** Next.js แสดงผลผ่าน origin เดียวกับ Axum โดยให้ reverse proxy ส่ง /api ไป Rust ตรง
ใช้ application services ร่วมจาก API, worker และ MCP server ไม่คัดลอกกฎไว้ใน Next.js, prompt หรือ LINE handler
บันทึกโครงสร้างใน docs/DECISIONS.md ก่อน implementation และเผยแพร่ OpenAPI จากสัญญาเดียวเมื่อเริ่มพัฒนา

## ลำดับการทำงาน

1. **รับคำสั่ง** Website ส่ง POST พร้อม session และ CSRF รับแชทและสถานะผ่าน SSE ส่วน LINE รับ webhook จาก raw body ตรวจ HMAC-SHA256 ก่อนแปลง JSON แยก event ตาม webhookEventId และบันทึกก่อนตอบ 2xx
2. **ค้นหาและจัดตะกร้า** Rust ผูก principal กับช่องทาง ให้ AI ใช้เฉพาะเครื่องมือใน allowlist ตรวจ schema และสิทธิ์ทุกครั้ง ตัดข้อความแฝงคำสั่งออกจากการตัดสินธุรกรรม ใช้ prompt ตามข้อ 12 และ mock LLM ที่ทำซ้ำได้ เก็บข้อมูลส่งผ่านฟอร์มจำกัดสิทธิ์ ส่งเข้าแชทเพียง address_ref
3. **เสนอราคา** คำนวณจาก catalog และนโยบายร้านในฐานข้อมูล สร้าง snapshot พร้อมวันหมดอายุ แสดงปุ่มตามช่องทาง LINE ส่ง postback อ้างถึงผู้ใช้และ quote ที่ผูกไว้ฝั่ง server ข้อความ “ยืนยัน” แสดงปุ่มเท่านั้น
4. **รับความยินยอม** ตรวจผู้กดและความตรงกันของคำขอ ล็อก quote ตรวจการยืนยันเดิมก่อนตรวจอายุสำหรับรายการใหม่ ตรวจ cart/version ราคา ที่อยู่ วิธีจ่ายและสต็อก บันทึก consent, order, reservation, payment intent, idempotency key กับงานสร้างรายการใน PostgreSQL transaction เดียว ล้มเหลวให้ rollback ทั้งชุด
5. **หลัง commit** worker อ่านงานที่ commit แล้ว เรียก MCP ผ่าน host ด้วยสิทธิ์บริการเฉพาะวิธีที่กดยืนยัน บันทึกผลก่อนส่ง SSE หรือจัดคิว LINE reply/push การ retry ข้อความอ่านสถานะและลิงก์เดิมเท่านั้น หากไม่ทราบว่าสร้างสำเร็จหรือไม่ให้ inquiry ก่อนทำซ้ำ
   ตรวจสิทธิ์ก่อนเปิด Mock Payment Link ด้วย session เจ้าของบนเว็บหรือ LINE ID token ที่ตรวจฝั่ง server ผ่าน resolveLineMockCheckout ตาม [สัญญาช่องทาง](contracts/channels.md)
6. **ปิดยอด** รวมผลจากการตรวจสถานะและเหตุการณ์ผู้ให้บริการที่จุดเดียว ตรวจหลักฐานและล็อก order เปลี่ยน payment เป็น SUCCEEDED, order เป็น PAID, ย้าย reserved เป็น sold และเขียน outbox ครั้งเดียว ให้เว็บและ LINE อ่านสถานะที่ commit แล้ว
7. **ข้อยกเว้น** การสลับวิธีบนเว็บต้องยกเลิกรายการเดิมสำเร็จและกดยืนยันใหม่ ใช้ order และ reservation เดิม ลิงก์ LINE หมดอายุแจ้งสถานะโดยไม่ออกใหม่ เมื่อ UNKNOWN ครบเวลาจอง ต่อครั้งเดียว 15 นาทีแล้วกักเพื่อ REVIEW_REQUIRED ตาม [วงจรสถานะ](data-model.md)

## ลำดับส่งมอบตาม spec.md

เริ่ม T001 ด้วยการตรวจ Git และกฎละเว้นไฟล์ เตรียมรายการสิทธิ์ LINE OA และ HTTPS ใน T002 ทบทวนต้นแบบที่กดได้ใน T004 ก่อนสร้างหน้าร้าน ตั้ง CI ขั้นพื้นฐานใน T007 แล้วขยายชุดตรวจตามงานที่เพิ่มขึ้น T053 ตรวจซ้ำจาก checkout ใหม่ หากยังไม่มีช่องทดสอบให้ทำ fixtures ต่อและคง T048–T049 กับ T054 ไว้รอตรวจ

- **Phase 0 ของโครงการ** ก่อนเขียนระบบหลัก ยืนยัน dependencies และจัดทำ docs/PRD.md, ARCHITECTURE.md, SECURITY.md พร้อม threat model, PAYSO_INTEGRATION.md, IMPLEMENTATION_PLAN.md, TEST_PLAN.md และ DECISIONS.md รวมทั้ง design system และสัญญา API ตามข้อ 2 และ 14
- **Phase 1** สร้าง migration, seed และบริการร่วม พิสูจน์ rollback, concurrent checkout และ stock conservation กับ PostgreSQL จริงก่อนต่อเครือข่าย
- **Phase 2** เดิน Website Link ครบวงจรบน mock ก่อนเพิ่ม QR และ LINE ใช้ MCP จริง ทดสอบ recovery และ delivery แยกกัน
- **Phase 3** ตรวจทั้งสามเส้นทางพร้อมกัน รวม LINE OA ที่ได้รับอนุญาตผ่าน HTTPS และ Mock Payment Link ที่มือถือเปิดได้ บันทึกผลใน docs/PROGRESS.md แยกจาก fixtures พร้อมหลักฐานที่ปกปิดข้อมูล ห้ามสรุปผ่านหากยังไม่ได้ทดสอบจริง

หลัง T054 ให้ใช้ [รายการงาน Phase 4–5](../phase-4-5.md) สำหรับการส่งมอบ MVP และการตรวจ Payso แยกจากการอนุมัติ Live

## Complexity Tracking

ไม่มีข้อยกเว้นจาก Constitution งานเบื้องหลังใช้ PostgreSQL เดิมเพื่อไม่ให้การส่งข้อความล้มเหลวทำธุรกรรมซ้ำ
