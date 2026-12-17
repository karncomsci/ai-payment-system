import { createHmac } from "node:crypto";
import { expect, test } from "@playwright/test";

const TEST_LINE_SECRET = "test-line-channel-secret-not-live";
const TEST_LINE_DESTINATION = "U11111111111111111111111111111111";

function signLineBody(rawBody: string, secret = TEST_LINE_SECRET): string {
  return createHmac("sha256", secret).update(rawBody, "utf8").digest("base64");
}

test.describe("US3 · LINE Fixtures (T047 — local/CI without real LINE credentials)", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test("LINE webhook rejects invalid MAC before parsing and accepts signed fixture idempotently", async ({
    request,
  }) => {
    const rawBody = JSON.stringify({
      destination: TEST_LINE_DESTINATION,
      events: [
        {
          type: "message",
          webhookEventId: "01JLINEFIXTURE0000000000001",
          deliveryContext: { isRedelivery: false },
          timestamp: Date.now(),
          source: { type: "user", userId: "Uaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" },
          message: { id: "msg-1", type: "text", text: "สนใจเสื้อดำไซซ์ M" },
        },
      ],
    });

    const badSig = await request.post("/api/v1/line/webhook", {
      headers: {
        "Content-Type": "application/json",
        "X-Line-Signature": "invalid-signature",
      },
      data: rawBody,
    });
    expect(badSig.status()).toBe(401);

    const validSig = signLineBody(rawBody);
    const first = await request.post("/api/v1/line/webhook", {
      headers: {
        "Content-Type": "application/json",
        "X-Line-Signature": validSig,
      },
      data: rawBody,
    });
    expect(first.status()).toBe(200);

    // Duplicate webhookEventId with identical raw bytes must remain idempotent (200).
    const dup = await request.post("/api/v1/line/webhook", {
      headers: {
        "Content-Type": "application/json",
        "X-Line-Signature": validSig,
      },
      data: rawBody,
    });
    expect(dup.status()).toBe(200);
  });

});
