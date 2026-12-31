// Thin fetch wrapper for /api/v1. Cookie session + CSRF header on mutations.

export type Health = "ok" | "warning" | "critical" | "unknown";
export type Basis = "confirmed" | "declared" | "observed" | "inferred";

export interface EntitySummary {
  id: string;
  provider: string;
  kind: string;
  name: string;
  namespace: string | null;
  natural_key: string;
  health: Health;
  labels: Record<string, string>;
  last_seen_at: string;
  deleted_at: string | null;
  stale: boolean;
}

export interface Entity extends EntitySummary {
  provider_kind: string;
  incarnation: string | null;
  attributes: Record<string, unknown>;
  first_seen_at: string;
}

export interface Page<T, C = string> {
  items: T[];
  next_cursor: C | null;
}

export interface EndpointRef {
  key: string;
  id: string | null;
  kind: string | null;
  name: string | null;
  namespace: string | null;
  health: Health | null;
  resolved: boolean;
}

export interface EvidenceItem {
  basis: Exclude<Basis, "confirmed">;
  rule_id: string;
  detail: Record<string, unknown>;
  observed_at: string;
}

export interface Relation {
  rel_type: string;
  basis: Basis;
  evidence: EvidenceItem[];
  last_observed_at: string;
  from: EndpointRef;
  to: EndpointRef;
}

export interface Change {
  id: number;
  at: string;
  change: "created" | "updated" | "recreated" | "deleted" | "restored";
  diff: Record<string, unknown>;
  entity: { id: string; kind: string; name: string; namespace: string | null };
}

export interface Provider {
  id: string;
  name: string;
  kind: string;
  connected: boolean;
  last_error: string | null;
  last_connected_at: string | null;
}

export interface Overview {
  providers: Provider[];
  entities: number;
  namespaces: number;
  health: Partial<Record<Health, number>>;
  kinds: { kind: string; count: number; critical: number; warning: number }[];
  changes_24h: number;
  attention: EntitySummary[];
}

export type KindState =
  | { state: "syncing"; at: string }
  | { state: "synced"; count: number; at: string }
  | { state: "forbidden"; reason: string; at: string }
  | { state: "error"; reason: string; at: string };

export interface DiscoveryStatus {
  providers: (Provider & { kind_status: Record<string, KindState>; inventory_counts: Record<string, number> })[];
  kinds_by_state: Record<string, number>;
}

export type Principal =
  | { type: "user"; id: string; username: string; role: "viewer" | "operator" | "admin" }
  | { type: "token"; id: string; name: string; scopes: string[] };

export interface AuthState {
  setup_required: boolean;
  user: Principal | null;
}

export interface Token {
  id: string;
  name: string;
  scopes: string[];
  created_by: string | null;
  created_at: string;
  expires_at: string | null;
  last_used_at: string | null;
  revoked_at: string | null;
}

export interface AuditEvent {
  id: number;
  at: string;
  actor_type: string;
  actor_id: string | null;
  action: string;
  target: string | null;
  outcome: "ok" | "denied" | "error";
  duration_ms: number | null;
  detail: Record<string, unknown>;
}

export interface McpStatus {
  endpoint: string;
  transport: string;
  auth: string;
  tools: { name: string; description: string; required_scope: string }[];
}

export class ApiError extends Error {
  constructor(
    public status: number,
    message: string,
  ) {
    super(message);
  }
}

export async function api<T>(path: string, init: RequestInit = {}): Promise<T> {
  const method = (init.method ?? "GET").toUpperCase();
  const headers = new Headers(init.headers);
  if (method !== "GET" && method !== "HEAD") headers.set("x-homeops-csrf", "1");
  if (init.body && !headers.has("content-type")) headers.set("content-type", "application/json");
  const res = await fetch(`/api/v1${path}`, { ...init, method, headers, credentials: "same-origin" });
  if (!res.ok) {
    let detail = res.statusText;
    try {
      const problem = await res.json();
      detail = problem.detail ?? detail;
    } catch {
      /* not JSON */
    }
    throw new ApiError(res.status, detail);
  }
  return res.status === 204 ? (undefined as T) : res.json();
}

export function qs(params: Record<string, string | number | boolean | null | undefined>): string {
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v !== undefined && v !== null && v !== "") p.set(k, String(v));
  const s = p.toString();
  return s ? `?${s}` : "";
}

export interface ImpactItem {
  entity: EndpointRef;
  depth: number;
  /** Other targets of the same relationship that are NOT affected: > 0 means likely degraded, not down. */
  alternatives: number;
  via: { rel_type: string; basis: Basis; to_key: string };
}

export interface Impact {
  affected: ImpactItem[];
  truncated: boolean;
}

export interface RelationSet {
  relations: Relation[];
  truncated: boolean;
}
