/**
 * Authenticated SSE client with cursor deduplication and snapshot fallback (T029).
 *
 * Follows `contracts/channels.md`:
 * - Uses same-origin `EventSource("/api/v1/events")` carrying the HttpOnly session cookie.
 * - Deduplicates events by `lastEventId` so reconnect replays never render duplicate entries.
 * - Triggers `onSnapshotFallback` on `snapshot.required` or connection errors so the UI
 *   reloads state via read-only GET endpoints without ever re-POSTing mutations.
 */

export type StorefrontEventKind =
  | "message.delta"
  | "message.completed"
  | "cart.updated"
  | "quote.ready"
  | "order.updated"
  | "payment.status"
  | "snapshot.required"
  | "error";

export interface StorefrontEvent {
  id: string | null;
  kind: StorefrontEventKind;
  data: Record<string, unknown>;
}

export interface EventStreamHandlers {
  onEvent: (event: StorefrontEvent) => void;
  onSnapshotFallback?: () => void;
  onConnectionChange?: (connected: boolean) => void;
}

export interface EventStreamController {
  lastEventId: () => string | null;
  close: () => void;
}

const SUBSCRIBED_KINDS: readonly StorefrontEventKind[] = [
  "message.delta",
  "message.completed",
  "cart.updated",
  "quote.ready",
  "order.updated",
  "payment.status",
  "snapshot.required",
  "error",
];

export function connectStorefrontEvents(
  handlers: EventStreamHandlers,
  endpoint = "/api/v1/events",
): EventStreamController {
  const seenIds = new Set<string>();
  let latestId: string | null = null;
  let closed = false;

  const source = new EventSource(endpoint, { withCredentials: true });

  source.onopen = () => {
    if (!closed) {
      handlers.onConnectionChange?.(true);
    }
  };

  source.onerror = () => {
    if (!closed) {
      handlers.onConnectionChange?.(false);
      handlers.onSnapshotFallback?.();
    }
  };

  for (const kind of SUBSCRIBED_KINDS) {
    source.addEventListener(kind, (rawEvent: Event) => {
      if (closed) return;
      const message = rawEvent as MessageEvent<string>;
      const eventId = message.lastEventId || null;

      if (eventId) {
        if (seenIds.has(eventId)) {
          return;
        }
        seenIds.add(eventId);
        latestId = eventId;
      }

      let parsed: Record<string, unknown> = {};
      if (message.data) {
        try {
          const decoded: unknown = JSON.parse(message.data);
          if (decoded && typeof decoded === "object" && !Array.isArray(decoded)) {
            parsed = decoded as Record<string, unknown>;
          }
        } catch {
          return;
        }
      }

      if (kind === "snapshot.required") {
        handlers.onSnapshotFallback?.();
      }
      handlers.onEvent({ id: eventId, kind, data: parsed });
    });
  }

  return {
    lastEventId: () => latestId,
    close: () => {
      closed = true;
      source.close();
    },
  };
}
