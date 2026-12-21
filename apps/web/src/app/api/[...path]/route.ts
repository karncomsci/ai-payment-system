// Same-origin proxy to the Rust API (`API_ORIGIN`). A Route Handler is used
// instead of a Next.js rewrite because rewrites buffer streaming responses,
// which breaks the SSE event stream (T029/T030).

import { securityHeaders } from "../../../lib/security-headers";

const ALLOWED_REQUEST_HEADERS = [
  "accept",
  "authorization",
  "content-type",
  "cookie",
  "origin",
  "referer",
  "x-csrf-token",
  "last-event-id",
  "stripe-signature",
  "user-agent",
] as const;

const STRIPPED_RESPONSE_HEADERS = [
  "content-encoding",
  "content-length",
  "connection",
  "keep-alive",
  "transfer-encoding",
  "te",
  "trailer",
  "upgrade",
  "proxy-authenticate",
  "proxy-authorization",
] as const;

const UPSTREAM_TIMEOUT_MS = 30_000;

type Context = { params: Promise<{ path: string[] }> };

function isValidPathSegment(segment: string): boolean {
  return (
    segment.length > 0 &&
    segment !== "." &&
    segment !== ".." &&
    !segment.includes("/") &&
    !segment.includes("\\")
  );
}

function invalidPathResponse(): Response {
  return Response.json(
    { error: "invalid_path" },
    { status: 400, headers: securityHeaders() },
  );
}

async function proxy(request: Request, context: Context) {
  const { path } = await context.params;
  if (path.length === 0 || !path.every(isValidPathSegment)) {
    return invalidPathResponse();
  }

  const apiOrigin = process.env.API_ORIGIN ?? "http://api:8080";
  const expectedOrigin = new URL(apiOrigin).origin;
  const target = new URL(
    `/api/${path.map(encodeURIComponent).join("/")}${new URL(request.url).search}`,
    apiOrigin,
  );
  if (target.origin !== expectedOrigin || !target.pathname.startsWith("/api/")) {
    return invalidPathResponse();
  }

  const headers = new Headers();
  for (const name of ALLOWED_REQUEST_HEADERS) {
    const value = request.headers.get(name);
    if (value !== null) {
      headers.set(name, value);
    }
  }
  const forwardedFor = request.headers.get("x-forwarded-for");
  if (forwardedFor) {
    const trustedClientIp = forwardedFor
      .split(",")
      .map((entry) => entry.trim())
      .filter(Boolean)
      .at(-1);
    if (trustedClientIp) {
      headers.set("x-forwarded-for", trustedClientIp);
    }
  }

  const isSse = target.pathname === "/api/v1/events";
  const signal =
    !isSse && typeof AbortSignal.any === "function" && typeof AbortSignal.timeout === "function"
      ? AbortSignal.any([request.signal, AbortSignal.timeout(UPSTREAM_TIMEOUT_MS)])
      : request.signal;

  const hasBody = request.method !== "GET" && request.method !== "HEAD";
  const init: RequestInit & { duplex?: "half" } = {
    method: request.method,
    headers,
    body: hasBody ? request.body : undefined,
    redirect: "manual",
    cache: "no-store",
    signal,
  };
  if (hasBody) init.duplex = "half";
  const upstream = await fetch(target, init);

  const responseHeaders = new Headers(upstream.headers);
  for (const name of STRIPPED_RESPONSE_HEADERS) {
    responseHeaders.delete(name);
  }
  for (const [key, value] of Object.entries(securityHeaders())) {
    responseHeaders.set(key, value);
  }
  return new Response(upstream.body, {
    status: upstream.status,
    headers: responseHeaders,
  });
}

export const GET = proxy;
export const POST = proxy;
export const PUT = proxy;
export const PATCH = proxy;
export const DELETE = proxy;
export const HEAD = proxy;
