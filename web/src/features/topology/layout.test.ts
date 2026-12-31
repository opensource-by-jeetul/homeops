import { expect, test } from "vitest";
import type { EndpointRef, Relation } from "../../lib/api";
import { buildGraph, kindOfKey } from "./layout";

const ref = (key: string, resolved = true): EndpointRef => ({
  key, id: resolved ? key : null, kind: resolved ? kindOfKey(key) : null, name: key.split("/").at(-1)!,
  namespace: null, health: resolved ? "ok" : null, resolved,
});
const rel = (from: string, rel_type: string, to: string, toResolved = true): Relation => ({
  rel_type, basis: "declared", evidence: [], last_observed_at: "", from: ref(from), to: ref(to, toResolved),
});

const sample = [
  rel("networking.k8s.io/Ingress/shop/web", "routes_to", "Service/shop/api"),
  rel("Service/shop/api", "routes_to", "Pod/shop/api-1"),
  rel("Pod/shop/api-1", "runs_on", "Node/-/n1"),
  rel("Pod/shop/api-1", "references", "ConfigMap/shop/cfg"),
  rel("Pod/shop/api-1", "references", "Secret/shop/db", false),
  rel("Pod/shop/api-1", "runs_on", "Node/-/n1"), // duplicate (e.g. from two traversal levels)
];

test("kindOfKey keeps API groups", () => {
  expect(kindOfKey("apps/Deployment/shop/api")).toBe("apps/Deployment");
  expect(kindOfKey("Node/-/n1")).toBe("Node");
});

test("supporting kinds are hidden unless asked for, and duplicates collapse", () => {
  const lean = buildGraph(sample, false);
  expect(lean.nodes.map((n) => n.key).sort()).toEqual(["Node/-/n1", "Pod/shop/api-1", "Service/shop/api", "networking.k8s.io/Ingress/shop/web"]);
  expect(lean.edges).toHaveLength(3);
  const full = buildGraph(sample, true);
  expect(full.nodes).toHaveLength(6);
  expect(full.nodes.find((n) => n.key === "Secret/shop/db")!.ref.resolved).toBe(false);
});

test("layout reads left to right in dependency order", () => {
  const x = Object.fromEntries(buildGraph(sample, false).nodes.map((n) => [n.key, n.x]));
  expect(x["networking.k8s.io/Ingress/shop/web"]!).toBeLessThan(x["Service/shop/api"]!);
  expect(x["Service/shop/api"]!).toBeLessThan(x["Pod/shop/api-1"]!);
  expect(x["Pod/shop/api-1"]!).toBeLessThan(x["Node/-/n1"]!);
});
