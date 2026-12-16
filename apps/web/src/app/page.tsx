export default function Storefront() {
  return (
    <>
      <header className="border-b border-loom-ink/15">
        <div className="mx-auto flex max-w-6xl flex-wrap items-center justify-between gap-3 px-5 py-4 sm:px-8">
          <span className="text-3xl font-bold tracking-tighter">LOOM.</span>
          <span className="rounded-full bg-loom-wash px-3 py-1 text-sm font-medium">
            ร้านตัวอย่าง
          </span>
        </div>
      </header>
      <main className="mx-auto max-w-6xl px-5 py-10 sm:px-8 sm:py-16">
        <h1 className="text-4xl font-semibold tracking-tight sm:text-5xl">
          เลือกซื้อเสื้อผ้า
        </h1>
        <p className="mt-4 text-loom-accent">แคตตาล็อกกำลังเตรียมเปิดให้เลือกซื้อ</p>
      </main>
    </>
  );
}
