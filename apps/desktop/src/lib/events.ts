// Subscription to the single backend event stream (`app://event`).

import { events } from "../bindings";
import type { EventEnvelopeDto } from "../bindings";

export type AppEventEnvelope = EventEnvelopeDto;
export type AppEventHandler = (envelope: EventEnvelopeDto) => void;
export type Unsubscribe = () => void;

function isEnvelope(value: unknown): value is EventEnvelopeDto {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Record<string, unknown>;
  return typeof candidate.seq === "number" && typeof candidate.event === "object" && candidate.event !== null;
}

/**
 * Subscribes to `app://event`. Resolves only after the Tauri listener is registered,
 * which is what the bootstrap sequence relies on (listen BEFORE `app_snapshot`).
 */
export async function subscribeAppEvents(handler: AppEventHandler): Promise<Unsubscribe> {
  const unlisten = await events.appEvent.listen((event) => {
    if (isEnvelope(event.payload)) handler(event.payload);
  });
  let disposed = false;
  return () => {
    if (disposed) return;
    disposed = true;
    try {
      unlisten();
    } catch {
      // The listener may already be gone (window closing); nothing to clean up then.
    }
  };
}
