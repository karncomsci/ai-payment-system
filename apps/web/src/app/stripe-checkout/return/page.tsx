import Link from "next/link";
import { ReturnStatus } from "./status";

export default async function StripeReturnPage({ searchParams }: {
  searchParams: Promise<{ session_id?: string | string[] }>;
}) {
  const { session_id } = await searchParams;
  const id = typeof session_id === "string" && /^cs_test_[A-Za-z0-9_]{1,240}$/.test(session_id)
    ? session_id : null;
  return (
    <main className="checkout-page">
      <section className="panel checkout-panel">
        <span className="test-tag">TEST · ไม่ใช่เงินจริง</span>
        <h1>สถานะรายการทดสอบ Stripe</h1>
        <ReturnStatus id={id} />
        <Link className="primary-button" href="/">กลับหน้าร้าน</Link>
      </section>
    </main>
  );
}
