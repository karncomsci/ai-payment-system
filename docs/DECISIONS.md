# บันทึกการตัดสินใจ • 2026-12-16

## ขอบเขตปัจจุบัน · เว็บไซต์และ Stripe

ใช้ [สเปกฉบับ 2.0](../spec.md) และ [แผนปัจจุบัน](../specs/001-enable-dual-channel-checkout/plan.md) เป็นเกณฑ์ส่งมอบ คงชื่อโฟลเดอร์สเปกเดิมเพื่อรักษาลิงก์อ้างอิง เก็บ migration และข้อมูลช่องทางเดิมเพื่อรองรับการอ่านย้อนหลัง หน้าและขั้นตอนซื้อบนเว็บใช้ session ของเว็บไซต์

Stripe Checkout Studio ใช้ Embedded Form ใน Next.js และเรียก Stripe API รุ่น Dahlia จาก Axum โดยตรง การทดสอบแบบฟอร์มใช้ Price ใน Stripe test mode แยกจาก order workflow เมื่อผูกกับคำสั่งซื้อ ให้ Rust ใช้ order snapshot, worker และ settlement transaction เดิม รายละเอียดการตั้งค่าและเกณฑ์ก่อนเปิด Live อยู่ใน [คู่มือ Stripe](../STRIPE_INTEGRATION_TODO.md)

## ADR 01 โครงสร้าง

ใช้ monorepo แยก apps/web สำหรับ Next.js, backend/crates สำหรับ Rust พร้อม worker และ MCP binary, backend/migrations และ backend/seeds สำหรับฐานข้อมูล, prompts สำหรับนโยบาย AI, contracts สำหรับสำเนาเผยแพร่, tests/e2e สำหรับ Playwright ต้นฉบับ API อยู่ใน [สเปกฟีเจอร์](../specs/001-enable-dual-channel-checkout/contracts/openapi.yaml) ต้องเทียบสำเนาก่อนส่งมอบ ป้องกันกฎธุรกรรมแตกแขนงด้วยบริการ Rust ชุดเดียว

## ADR 02 ชุดเวอร์ชันสำหรับตรวจความเข้ากันได้

ตรวจ manifest ตาม tag ทางการในวันที่ข้างต้น ตัวเลขเป็นฐานตรวจสอบ ไม่ได้พิสูจน์การ build หรือผลสแกนช่องโหว่ ตรึงผ่าน lockfile หลังตรวจ patch ความปลอดภัยก่อน T005 และ T006

- Node 24.22.1 ที่ตรวจพบผ่านขั้นต่ำ 20.9 ของ [Next.js 16.2.6](https://github.com/vercel/next.js/blob/v16.2.6/packages/next/package.json) ใช้ React ในช่วง ^19.0.0, [TypeScript 5.9.3](https://github.com/microsoft/TypeScript/blob/v5.9.3/package.json) strict, [Tailwind 4.1.18](https://github.com/tailwindlabs/tailwindcss/blob/v4.1.18/packages/tailwindcss/package.json), [Playwright 1.58.2](https://github.com/microsoft/playwright/blob/v1.58.2/packages/playwright-test/package.json) ตาม dev dependency ของ Next
- [Rust 1.94.0](https://github.com/rust-lang/rust/blob/1.94.0/src/version) และ [rmcp 1.1.0](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v1.1.0/crates/rmcp/Cargo.toml) edition 2024 ใช้ stdio ภายใน ตรวจ protocol version ตอน initialize, tools/list และ tools/call แยก AI จาก worker ห้ามเปิด server สาธารณะ
- [Axum 0.8.8](https://github.com/tokio-rs/axum/blob/axum-v0.8.8/axum/Cargo.toml) ใช้ [Tokio 1.49.0](https://github.com/tokio-rs/tokio/blob/tokio-1.49.0/tokio/Cargo.toml) อยู่ในช่วง 1.44 ขึ้นไปของสาย 1.x และช่วงของ rmcp ใช้ Serde 1.x, tracing 0.1 และ Reqwest 0.13.2 ตาม manifest ของ rmcp
- [PostgreSQL 17.9](https://github.com/postgres/postgres/blob/REL_17_9/configure.ac) แยก test DB ใช้ฐานทดสอบแยก
- [ตัวอย่าง Postgres ใน Axum 0.8.8](https://github.com/tokio-rs/axum/blob/axum-v0.8.8/examples/sqlx-postgres/Cargo.toml) ระบุ SQLx 0.8 และ runtime-tokio-rustls กับ postgres ใช้ช่วงรุ่นนี้ร่วมกับ Tokio 1.x
- [ตัวอย่าง Docker ของ Next.js 16.2.6](https://github.com/vercel/next.js/blob/v16.2.6/examples/with-docker/package.json) ใช้ React 19.x ตรงกับ peer dependency ของ Next ตรวจ patch ที่รองรับและล็อกคู่ react/react-dom ให้ตรงกันใน T006
- [rmcp 1.1.0 ProtocolVersion](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v1.1.0/crates/rmcp/src/model.rs) ระบุ LATEST ในรุ่นนี้เป็น 2025-06-18 ตรวจรุ่นที่เจรจาได้จริงกับ client แต่ละตัวใน T021 อย่าสมมติว่า client ทุกตัวใช้รุ่นเดียวกัน

## ADR 03 สิทธิ์การสลับ Agent

| เครื่องมือ | การเข้าใช้สำหรับพัฒนา | MCP | สิทธิ์ตอบลูกค้าอัตโนมัติ |
|---|---|---|---|
| [Claude Code](https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md) | Claude account ตามสิทธิ์ | พบ claude mcp --help | UNVERIFIED |
| [Codex](https://github.com/openai/codex) | Sign in with ChatGPT ตามแพ็กเกจ | พบ codex mcp --help | ยืนยันโดยเจ้าของ 18 ธ.ค. 2026 (บัญชี ChatGPT ปัจจุบัน) |
| [Gemini CLI](https://github.com/google-gemini/gemini-cli) | Google OAuth ตามสิทธิ์ | README ระบุ MCP ยังไม่พบ CLI ใน PATH | UNVERIFIED |

เจ้าของกำหนดให้ Claude, Codex/OpenAI และ Gemini ใช้ Subscription ผ่านการลงชื่อเข้าใช้ทางการของแต่ละรายเท่านั้น API key, API credits และค่า API ตามการใช้งานอยู่นอกขอบเขตทั้งตัวหลักและตัวสำรอง ยังไม่ได้ทดสอบบัญชีหรือ handshake รายตัว T021 ใช้ข้อมูลจำลองแยกผลตาม client และแยกจากหลักฐานสิทธิ์ตอบลูกค้าอัตโนมัติ ฝั่งร้านคง mock จนกว่าจะยืนยันสิทธิ์ได้ ตรวจซ้ำตาม [research](../specs/001-enable-dual-channel-checkout/research.md)
T006 ใช้ npm และจะบันทึก package-lock.json ใน apps/web ตรึง Next.js 16.2.6, React กับ React DOM 19.3.1 (ตรวจพบ package คู่เวอร์ชันเดียวกันในเครื่อง), TypeScript 5.9.3, Tailwind 4.1.18 และ Playwright 1.58.2 การติดตั้งและ smoke ด้วยรุ่นที่ตรึงยังรอตรวจตาม PROGRESS.md

### ตรวจช่องทาง Login และเครื่องมือใน T021

| Client | ผลตรวจใน shell นี้ | MCP ของ client และสิทธิ์ตอบลูกค้าจริง |
|---|---|---|
| Claude Code 2.1.339 | คู่มือ CLI ระบุว่า claude auth login --claudeai ใช้ Claude Subscription สถานะจาก CLI ยังไม่พบการลงชื่อเข้าใช้ | รอตรวจ handshake จาก CLI และสิทธิ์ตอบลูกค้า |
| Codex CLI 0.177.4 | codex login status ยังไม่ยืนยันการลงชื่อเข้าใช้ด้วย ChatGPT ใช้การลงชื่อเข้าใช้ทางการของ ChatGPT สำหรับโครงการนี้ | รอตรวจ handshake จาก CLI และสิทธิ์ตอบลูกค้า |
| [Google Antigravity CLI](https://antigravity.google/product/antigravity-cli) 1.5.26 | พบคำสั่ง agy และ mcp help ในเครื่อง [Google ย้ายบัญชีบุคคลและ Google AI Pro/Ultra ไป Antigravity CLI เมื่อ 18 มิถุนายน 2026](https://developers.googleblog.com/an-important-update-transitioning-gemini-cli-to-antigravity-cli/) | รอตรวจ Login, handshake จาก CLI และสิทธิ์ตอบลูกค้า |

การทดสอบฝั่งร้านใช้ rmcp client กับ server ใน checkout นี้ผ่าน stdio แยกจาก client ของผู้ให้บริการ ไม่มีการเรียกโมเดลจริงหรือทดสอบ API Credits ข้อสรุปการลงชื่อเข้าใช้จำกัดอยู่ที่ shell นี้ การเชื่อมต่อผ่าน MCP ไม่ได้ยืนยันสิทธิ์นำ Subscription มาให้บริการตอบลูกค้าอัตโนมัติ

เมื่อ 18 ธันวาคม 2026 เจ้าของระบบยืนยันเป็นลายลักษณ์อักษรว่าบัญชี ChatGPT ปัจจุบันมีสิทธิ์ใช้ Codex CLI ผ่าน Subscription ทางการเพื่อตอบลูกค้าอัตโนมัติ และไม่อนุญาตให้ใช้ API key หรือ API credits บันทึกนี้ใช้กับบัญชีปัจจุบันเท่านั้น หากเปลี่ยนบัญชี แพ็กเกจ หรือสิทธิ์หมดอายุ ต้องตรวจใหม่และปิดค่าก่อนเริ่ม API ใหม่ Claude Code และ Google Antigravity ยังคงเป็น UNVERIFIED

### ADR 03 · เงื่อนไขใช้งานปัจจุบัน

ต้องมีหลักฐานสิทธิ์ตอบลูกค้าอัตโนมัติของบัญชีปัจจุบันใน ADR 03 ก่อนให้ผู้ดูแลตั้ง CODEX_AUTOMATION_VERIFIED=true แยกจาก CODEX_AGENT_ENABLED=true และระบุ CODEX_BIN เป็น absolute path ตรวจตอนเริ่ม API เฉพาะผล Logged in using ChatGPT เมื่อเปลี่ยนบัญชีหรือสิทธิ์หมดอายุให้ปิดทั้งสองค่าและเริ่ม API ใหม่ ค่าเริ่มต้นใช้ MockLlm ค่านี้เป็นคำยืนยันของผู้ดูแล ห้ามตั้งจากผล login อย่างเดียว ให้โมเดลเสนอเครื่องมือเท่านั้น Rust สร้างข้อความที่แสดงแก่ลูกค้า

การตรวจ `codex login status` การเรียกโมเดลสำเร็จ หรือการทดสอบผ่าน UI ไม่ใช่หลักฐานสิทธิ์ตอบลูกค้าอัตโนมัติ หลักฐานต้องบันทึกไว้ใน ADR 03 ก่อน สำหรับ Codex มีคำยืนยันของเจ้าของระบบเมื่อ 18 ธันวาคม 2026 แล้ว จึงตั้ง `CODEX_AUTOMATION_VERIFIED=true` ได้ใน deployment ของบัญชีนั้น ค่าเริ่มต้นใน `.env.example` และ `compose.yaml` ยังเป็น `false` ทั้งสองค่า ส่วน Claude Code และ Google Antigravity ยังไม่มีหลักฐาน จึงคงเป็น UNVERIFIED และ P4-07 ยังเปิดจนกว่าจะครบทั้งผู้ให้บริการหลักและตัวสำรอง

## ADR 04 การเสริมความปลอดภัยและการแยกสิทธิ์ฐานข้อมูล · 2026-12-20

- API migration ใช้ connection owner ผ่าน `MIGRATION_DATABASE_URL` แล้วจึงสร้าง pool runtime จาก `DATABASE_URL` ที่เป็น `commerce_app`; migration `0018_runtime_role.sql` สร้าง/ปรับ role นี้เฉพาะ local commerce DB และ compose แยก password ของ owner กับ runtime ใน `.env.example` (ค่า local-only ห้ามใช้จริง)
- CSRF ใช้ HMAC-SHA256, rate limit แยก client/global, SSE มีเพดาน slot, admin ใช้ PBKDF2 600,000 รอบและยกเลิก session เมื่อเปลี่ยนรหัสผ่าน, Codex ใช้ `--sandbox read-only` และบน Linux ตั้ง process เป็น non-dumpable ก่อน spawn เพื่อกันการอ่าน environment ผ่าน `/proc`, cookie `Secure` เปิดอัตโนมัติบน HTTPS และ Next.js/Caddy ใช้ security headers ชุดเดียวกัน
- CSP อนุญาต Stripe Checkout Form ทางการ (`https://js.stripe.com` และ `https://*.stripe.com` สำหรับ frame/connect) เพราะหน้า `/stripe-checkout` ต้องใช้ Stripe.js; ห้ามเพิ่ม origin อื่นโดยไม่ตรวจผลทดสอบ
- ยังไม่เพิ่ม RLS และไม่เปิด Live payments; `cargo audit` ใน CI และการทดสอบ runtime role ถูกเพิ่มเป็นด่านตรวจก่อนส่งมอบ
