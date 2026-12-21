"use client";

import { FormEvent, useEffect, useState } from "react";

type Product = { id: string; slug: string; name_th: string; name_en: string; category: string };
type Variant = {
  id: string; product_id: string; sku: string; unit_price_minor: number;
  available: number; reserved: number; sold: number;
};
type Shipping = { shipping_option: string; service_area: string; fee_minor: number };
type Promotion = {
  code: string; coupon: string | null; minimum_quantity: number; fixed_minor: number | null;
  percentage_basis_points: number | null; maximum_discount_minor: number | null;
};
type CatalogData = {
  products: Product[]; variants: Variant[]; version: number | null;
  shipping: Shipping[]; promotions: Promotion[];
};

const BASE = "/api/v1/admin";

export function AdminCatalog({
  csrf,
  onUnauthorized,
}: {
  csrf: string;
  onUnauthorized: () => void;
}) {
  const [loaded, setLoaded] = useState<{ data: CatalogData; revision: number } | null>(null);
  const [productId, setProductId] = useState("");
  const [variantId, setVariantId] = useState("");
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [revision, setRevision] = useState(0);

  useEffect(() => {
    const request = new AbortController();
    async function load() {
      try {
        const response = await fetch(`${BASE}/catalog`, { signal: request.signal });
        if (response.status === 401) {
          setLoaded(null);
          onUnauthorized();
          return;
        }
        if (response.ok) setLoaded({ data: await response.json(), revision });
        else setError("โหลดข้อมูลร้านไม่ได้ กรุณาตรวจสอบเซสชันและสิทธิ์");
      } catch {
        if (!request.signal.aborted) setError("เชื่อมต่อระบบจัดการร้านไม่ได้");
      }
    }
    void load();
    return () => request.abort();
  }, [revision, onUnauthorized]);

  async function save(path: string, body: object) {
    setBusy(true);
    setError("");
    setMessage("");
    try {
      const response = await fetch(`${BASE}${path}`, {
        method: "PUT",
        headers: { "Content-Type": "application/json", "X-CSRF-Token": csrf },
        body: JSON.stringify(body),
      });
      if (response.status === 401) {
        setLoaded(null);
        onUnauthorized();
        return;
      }
      if (response.ok) {
        setMessage("บันทึกแล้ว");
        setRevision((value) => value + 1);
      } else if (response.status === 409) {
        setError("ข้อมูลเปลี่ยนระหว่างแก้ไข กรุณาโหลดข้อมูลล่าสุด");
      } else {
        setError("บันทึกไม่ได้ กรุณาตรวจข้อมูลและสิทธิ์แล้วลองอีกครั้ง");
      }
    } catch {
      setError("ยืนยันผลการบันทึกไม่ได้ กรุณาโหลดข้อมูลล่าสุด");
    } finally {
      setBusy(false);
    }
  }

  function submit(event: FormEvent<HTMLFormElement>, path: string, payload: (fields: FormData) => object) {
    event.preventDefault();
    void save(path, payload(new FormData(event.currentTarget)));
  }

  const data = loaded?.data;
  const formRevision = loaded?.revision;
  const product = data?.products.find((entry) => entry.id === productId) ?? data?.products[0];
  const variants = data?.variants.filter((entry) => entry.product_id === product?.id) ?? [];
  const variant = variants.find((entry) => entry.id === variantId) ?? variants[0];

  return (
    <section className="panel admin-content">
      <h2>สินค้า สต็อก และราคา</h2>
      {message && <p role="status">{message}</p>}
      {error && <p className="shop-error" role="alert">{error}</p>}
      <button type="button" className="outline-button" disabled={busy}
        onClick={() => { setError(""); setMessage(""); setRevision((value) => value + 1); }}>
        โหลดข้อมูลล่าสุด
      </button>
      {product && (
        <form className="address-form" key={`${product.id}-${formRevision}`}
          onSubmit={(event) => submit(event, `/catalog/products/${product.id}`, (fields) => Object.fromEntries(fields))}>
          <label>สินค้า
            <select className="admin-select" value={product.id} onChange={(event) => {
              setProductId(event.target.value);
              setVariantId("");
            }}>
              {data?.products.map((entry) => <option key={entry.id} value={entry.id}>{entry.name_th}</option>)}
            </select>
          </label>
          <label>ชื่อภาษาไทย<input name="name_th" defaultValue={product.name_th} required maxLength={120} /></label>
          <label>ชื่อภาษาอังกฤษ<input name="name_en" defaultValue={product.name_en} required maxLength={120} /></label>
          <label>หมวดหมู่
            <select className="admin-select" name="category" defaultValue={product.category}>
              <option value="tops">เสื้อ</option>
              <option value="layers">เสื้อคลุมและเสื้อกันหนาว</option>
              <option value="bottoms">กางเกง</option>
            </select>
          </label>
          <button type="submit" className="primary-button" disabled={busy}>บันทึกสินค้า</button>
        </form>
      )}
      {variant && (
        <form className="address-form" key={`${variant.id}-${formRevision}`}
          onSubmit={(event) => submit(event, `/catalog/variants/${variant.id}`, (fields) => ({
            unit_price_minor: Number(fields.get("price")), expected_unit_price_minor: variant.unit_price_minor,
            available: Number(fields.get("available")), expected_available: variant.available,
          }))}>
          <label>รหัสสินค้า
            <select className="admin-select" value={variant.id} onChange={(event) => setVariantId(event.target.value)}>
              {variants.map((entry) => <option key={entry.id} value={entry.id}>{entry.sku}</option>)}
            </select>
          </label>
          <label>ราคา (สตางค์)<input name="price" type="number" min="0" defaultValue={variant.unit_price_minor} required /></label>
          <label>จำนวนพร้อมขาย<input name="available" type="number" min="0" max="2147483647"
            defaultValue={variant.available} required /></label>
          <p>จอง {variant.reserved} ชิ้น · ขายแล้ว {variant.sold} ชิ้น</p>
          <button type="submit" className="primary-button" disabled={busy}>บันทึกราคาและสต็อก</button>
        </form>
      )}
      {data?.shipping.map((rule) => (
        <details key={`${rule.shipping_option}-${rule.service_area}-${formRevision}`}>
          <summary>ค่าจัดส่ง {rule.shipping_option} · {rule.service_area}</summary>
          <form className="address-form" onSubmit={(event) => submit(event, "/pricing", (fields) => ({
            version: data.version, change: { kind: "shipping", ...rule, fee_minor: Number(fields.get("fee")) },
          }))}>
            <label>ค่าจัดส่ง (สตางค์)<input name="fee" type="number" min="0" defaultValue={rule.fee_minor} required /></label>
            <button type="submit" className="primary-button" disabled={busy}>บันทึกค่าจัดส่ง</button>
          </form>
        </details>
      ))}
      {data?.promotions.map((rule) => (
        <details key={`${rule.code}-${formRevision}`}>
          <summary>โปรโมชัน {rule.coupon ?? rule.code}</summary>
          <form className="address-form" onSubmit={(event) => submit(event, "/pricing", (fields) => ({
            version: data.version,
            change: {
              kind: "promotion", code: rule.code, coupon: fields.get("coupon") || null,
              minimum_quantity: Number(fields.get("minimum")),
              fixed_minor: rule.fixed_minor === null ? null : Number(fields.get("discount")),
              percentage_basis_points: rule.percentage_basis_points === null ? null : Number(fields.get("discount")),
              maximum_discount_minor: fields.get("cap") ? Number(fields.get("cap")) : null,
            },
          }))}>
            {rule.coupon !== null && <label>รหัสคูปอง<input name="coupon" defaultValue={rule.coupon} maxLength={50} required /></label>}
            <label>จำนวนขั้นต่ำ<input name="minimum" type="number" min="1" defaultValue={rule.minimum_quantity} required /></label>
            <label>{rule.fixed_minor !== null ? "ส่วนลด (สตางค์)" : "ส่วนลด (หน่วย 0.01%)"}
              <input name="discount" type="number" min="0" max={rule.fixed_minor === null ? 10000 : undefined}
                defaultValue={rule.fixed_minor ?? rule.percentage_basis_points ?? 0} required />
            </label>
            <label>ส่วนลดสูงสุด (สตางค์)<input name="cap" type="number" min="0"
              defaultValue={rule.maximum_discount_minor ?? ""} /></label>
            <button type="submit" className="primary-button" disabled={busy}>บันทึกโปรโมชัน</button>
          </form>
        </details>
      ))}
    </section>
  );
}
