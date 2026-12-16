"use client";

import Link from "next/link";
import { useEffect, useState } from "react";
import { read } from "../../../lib/checkout";

export function ReturnStatus({ id }: { id: string | null }) {
  const [status, setStatus] = useState<"checking" | "paid" | "pending" | "settling" | "review" | "expired" | "unavailable">("checking");
  const [check, setCheck] = useState(0);
  const [orderId, setOrderId] = useState<string | null>(null);
  useEffect(() => {
    if (!id) return;
    const controller = new AbortController();
    void read<{ status: string; payment_status: string; order_id?: string | null; order_status?: string | null }>(`/stripe/checkout-sessions/${encodeURIComponent(id)}`, controller.signal)
      .then(({ status, payment_status, order_id, order_status }) => {
        if (controller.signal.aborted) return;
        setOrderId(order_id ?? null);
        if (order_status === "PAID") setStatus("paid");
        else if (order_status === "REVIEW_REQUIRED") setStatus("review");
        else if (status === "complete" && payment_status === "paid") setStatus(order_id ? "settling" : "paid");
        else if (status === "expired" || order_status === "CANCELLED") setStatus("expired");
        else setStatus("pending");
      })
      .catch(() => {
        if (!controller.signal.aborted) setStatus("unavailable");
      });
    return () => controller.abort();
  }, [id, check]);

  if (!id) return <p role="status">ไม่พบเลขอ้างอิงรายการทดสอบ</p>;
  const text = {
    checking: "กำลังตรวจสอบสถานะกับ Stripe",
    paid: "ชำระเงินทดสอบสำเร็จ",
    pending: "Stripe ยังไม่ยืนยันการชำระเงินทดสอบ",
    settling: "Stripe รับชำระแล้ว ร้านกำลังตรวจสอบคำสั่งซื้อ",
    review: "คำสั่งซื้อนี้ต้องตรวจสอบเพิ่มเติม",
    expired: "รายการทดสอบหมดอายุแล้ว",
    unavailable: "ตรวจสอบสถานะรายการทดสอบไม่ได้",
  }[status];

  return (
    <>
      <p role="status">{text}</p>
      {orderId && <Link className="outline-button" href={`/?order=${encodeURIComponent(orderId)}`}>ติดตามคำสั่งซื้อ</Link>}
      {(status === "pending" || status === "settling" || status === "review" || status === "unavailable") && (
        <button className="outline-button" type="button" onClick={() => {
          setStatus("checking");
          setCheck((previous) => previous + 1);
        }}>
          ตรวจสอบสถานะอีกครั้ง
        </button>
      )}
    </>
  );
}
