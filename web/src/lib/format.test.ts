import { describe, expect, it } from "vitest";
import type { Relation } from "./api";
import { groupRelations, relativeTime, shortValue, splitKind } from "./format";

const ref = (key: string) => ({ key, id: null, kind: null, name: null, namespace: null, health: null, resolved: true });
const rel = (from: string, to: string, rel_type: string, basis: Relation["basis"]): Relation => ({
  from: ref(from),
  to: ref(to),
  rel_type,
  basis,
  evidence: [],
  last_observed_at: "2026-12-31T00:00:00Z",
});

describe("groupRelations", () => {
  it("separates outgoing and incoming, outgoing first, strongest basis first", () => {
    const self = "Pod/shop/api-1";
    const groups = groupRelations(self, [
      rel("Service/shop/a", self, "routes_to", "declared"),
      rel("Service/shop/b", self, "routes_to", "confirmed"),
      rel(self, "Node/-/n1", "runs_on", "declared"),
    ]);
    expect(groups.map((g) => g.title)).toEqual(["runs_on →", "← routes_to"]);
    expect(groups[1]!.relations.map((r) => r.basis)).toEqual(["confirmed", "declared"]);
  });
});

describe("relativeTime", () => {
  const now = new Date("2026-12-31T12:00:00Z");
  it("formats seconds, minutes, hours and days", () => {
    expect(relativeTime("2026-12-31T11:59:30Z", now)).toBe("30s ago");
    expect(relativeTime("2026-12-31T11:30:00Z", now)).toBe("30m ago");
    expect(relativeTime("2026-12-31T06:00:00Z", now)).toBe("6h ago");
    expect(relativeTime("2026-12-25T12:00:00Z", now)).toBe("6d ago");
    expect(relativeTime(null, now)).toBe("never");
  });
});

describe("splitKind / shortValue", () => {
  it("splits api group from kind", () => {
    expect(splitKind("networking.k8s.io/Ingress")).toEqual({ short: "Ingress", group: "networking.k8s.io" });
    expect(splitKind("Pod")).toEqual({ short: "Pod", group: null });
  });
  it("renders values compactly", () => {
    expect(shortValue(["a:1", "b:2"])).toBe("a:1, b:2");
    expect(shortValue(null)).toBe("—");
    expect(shortValue({ cpu: "2" })).toBe('{"cpu":"2"}');
  });
});
