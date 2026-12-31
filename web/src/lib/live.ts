import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";

/** Queries whose data comes from discovered inventory; refetched when ingest reports changes. */
const LIVE_KEYS = new Set(["overview", "entities", "entity", "relations", "changes", "discovery", "graph", "impact"]);
/** Coalesce bursts (e.g. a resync re-listing every kind) into one refetch at most this often. */
const THROTTLE_MS = 2000;

export type LiveState = "live" | "connecting" | "offline";

/** Subscribes to /api/v1/events (SSE) and refreshes inventory views as the cluster changes. */
export function useLiveUpdates(): LiveState {
  const qc = useQueryClient();
  const [state, setState] = useState<LiveState>("connecting");
  useEffect(() => {
    const es = new EventSource("/api/v1/events");
    let timer: ReturnType<typeof setTimeout> | undefined;
    es.onopen = () => setState("live");
    // The browser reconnects by itself unless the server refused us (e.g. session expired).
    es.onerror = () => setState(es.readyState === EventSource.CLOSED ? "offline" : "connecting");
    es.addEventListener("inventory", () => {
      timer ??= setTimeout(() => {
        timer = undefined;
        void qc.invalidateQueries({ predicate: (q) => LIVE_KEYS.has(String(q.queryKey[0])) });
      }, THROTTLE_MS);
    });
    return () => {
      es.close();
      clearTimeout(timer);
    };
  }, [qc]);
  return state;
}
