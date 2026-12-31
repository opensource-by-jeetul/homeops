import type { Basis, Relation } from "./api";

const BASIS_RANK: Record<Basis, number> = { inferred: 0, observed: 1, declared: 2, confirmed: 3 };

export const BASIS_HELP: Record<Basis, string> = {
  confirmed: "Declared in configuration and observed at runtime",
  declared: "An API field explicitly names the target",
  observed: "Seen at runtime only",
  inferred: "Configuration suggests it; use is unproven",
};

export function relativeTime(iso: string | null | undefined, now: Date = new Date()): string {
  if (!iso) return "never";
  const s = Math.round((now.getTime() - new Date(iso).getTime()) / 1000);
  if (s < 0) return "just now";
  if (s < 45) return `${s}s ago`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m}m ago`;
  const h = Math.round(m / 60);
  if (h < 48) return `${h}h ago`;
  return `${Math.round(h / 24)}d ago`;
}

export function absoluteTime(iso: string | null | undefined): string {
  return iso ? new Date(iso).toLocaleString() : "—";
}

/** "networking.k8s.io/Ingress" -> { short: "Ingress", group: "networking.k8s.io" } */
export function splitKind(kind: string): { short: string; group: string | null } {
  const i = kind.lastIndexOf("/");
  return i < 0 ? { short: kind, group: null } : { short: kind.slice(i + 1), group: kind.slice(0, i) };
}

export interface RelationGroup {
  title: string;
  direction: "out" | "in";
  relations: Relation[];
}

/**
 * Groups relations of `selfKey` into "<rel_type> →" (outgoing) and "← <rel_type>" (incoming),
 * strongest basis first inside each group. Relations not touching `selfKey` (depth > 1) are
 * grouped by their own direction relative to their source.
 */
export function groupRelations(selfKey: string, relations: Relation[]): RelationGroup[] {
  const groups = new Map<string, RelationGroup>();
  for (const r of relations) {
    const direction = r.to.key === selfKey ? "in" : "out";
    const title = direction === "out" ? `${r.rel_type} →` : `← ${r.rel_type}`;
    const key = `${direction}:${r.rel_type}`;
    if (!groups.has(key)) groups.set(key, { title, direction, relations: [] });
    groups.get(key)!.relations.push(r);
  }
  const sorted = [...groups.values()].sort((a, b) =>
    a.direction === b.direction ? a.title.localeCompare(b.title) : a.direction === "out" ? -1 : 1,
  );
  for (const g of sorted) g.relations.sort((a, b) => BASIS_RANK[b.basis] - BASIS_RANK[a.basis]);
  return sorted;
}

export function shortValue(v: unknown): string {
  if (v === null || v === undefined) return "—";
  if (typeof v === "string") return v;
  if (typeof v === "number" || typeof v === "boolean") return String(v);
  if (Array.isArray(v) && v.every((x) => typeof x === "string")) return v.join(", ");
  return JSON.stringify(v);
}
