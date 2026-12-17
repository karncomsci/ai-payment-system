import { baht, type Language } from "../lib/checkout";

function modulesFrom(ref: string, size = 21) {
  let state = 2166136261;
  for (let index = 0; index < ref.length; index += 1) {
    state ^= ref.charCodeAt(index);
    state = Math.imul(state, 16777619) >>> 0;
  }
  const cells: Array<[number, number]> = [];
  const finder = (row: number, col: number) => {
    for (let r = 0; r < 7; r += 1) {
      for (let c = 0; c < 7; c += 1) {
        const edge = r === 0 || r === 6 || c === 0 || c === 6;
        const center = r >= 2 && r <= 4 && c >= 2 && c <= 4;
        if (edge || center) cells.push([row + r, col + c]);
      }
    }
  };
  finder(0, 0);
  finder(0, size - 7);
  finder(size - 7, 0);
  const reserved = (row: number, col: number) => {
    const inFinder = (r0: number, c0: number) => row >= r0 && row < r0 + 8 && col >= c0 && col < c0 + 8;
    return inFinder(0, 0) || inFinder(0, size - 8) || inFinder(size - 8, 0)
      || (row >= 8 && row <= 12 && col >= 8 && col <= 12);
  };
  for (let row = 0; row < size; row += 1) {
    for (let col = 0; col < size; col += 1) {
      if (reserved(row, col)) continue;
      state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
      if ((state & 0x10000) !== 0) cells.push([row, col]);
    }
  }
  return cells;
}

export function PromptPayCard({ qrRef, orderId, amountMinor, expiresAt, language, now }: {
  qrRef: string; orderId: string; amountMinor: number; expiresAt: string;
  language: Language; now: number;
}) {
  const th = language === "th";
  const expiry = new Intl.DateTimeFormat(th ? "th-TH" : "en-GB", {
    dateStyle: "short", timeStyle: "short", timeZone: "Asia/Bangkok",
  }).format(new Date(expiresAt));
  const cells = modulesFrom(qrRef);
  const expired = !(Date.parse(expiresAt) > now);
  return (
    <div className="promptpay-card" data-testid="promptpay-card">
      <div className="promptpay-heading">
        <span className="test-tag">TEST</span>
        <strong>{th ? "PromptPay QR จำลอง" : "Mock PromptPay QR"}</strong>
      </div>
      <p className="promptpay-warning">
        {th ? "ไม่ใช่ QR สำหรับโอนเงินจริง · ไม่สามารถสแกนจ่ายได้" : "Not a real transfer QR · cannot be scanned to pay"}
      </p>
      <svg className="promptpay-qr" data-testid="promptpay-qr" viewBox="-2 -2 25 25"
        role="img" aria-label={th ? "PromptPay QR จำลองสำหรับทดสอบ" : "Mock PromptPay QR for testing"}>
        <rect x="-2" y="-2" width="25" height="25" fill="#fff" />
        {cells.map(([row, col]) => (
          <rect key={`${row}-${col}`} x={col} y={row} width="1" height="1" fill="#182f29" />
        ))}
        <rect x="7" y="9" width="7" height="3" fill="#fff" stroke="#182f29" strokeWidth="0.25" />
        <text x="10.5" y="11.15" textAnchor="middle" fontSize="1.65" fontWeight="700" fill="#182f29">TEST</text>
      </svg>
      <dl className="promptpay-facts">
        <div><dt>{th ? "เลขอ้างอิง QR" : "QR reference"}</dt><dd data-testid="promptpay-ref">{qrRef}</dd></div>
        <div><dt>{th ? "เลขคำสั่งซื้อ" : "Order reference"}</dt><dd className="order-ref" data-testid="promptpay-order-ref">{orderId}</dd></div>
        <div><dt>{th ? "ยอดชำระ" : "Amount"}</dt><dd data-testid="promptpay-amount">{baht(amountMinor, language)}</dd></div>
        <div><dt>{th ? "ใช้ได้ถึง" : "Valid until"}</dt><dd data-testid="promptpay-expiry"><time dateTime={expiresAt}>{expiry}</time></dd></div>
      </dl>
      <p className="promptpay-instruction" data-testid="promptpay-instruction">
        {th
          ? "ทดสอบบนอุปกรณ์เครื่องเดียวเท่านั้น ไม่ต้องสแกนหน้าจอด้วยโทรศัพท์อีกเครื่อง"
          : "Test on this single device only; do not scan this screen with another phone."}
      </p>
      {expired && <p className="muted-text" role="status">{th ? "QR หมดอายุแล้ว" : "The QR has expired"}</p>}
    </div>
  );
}
