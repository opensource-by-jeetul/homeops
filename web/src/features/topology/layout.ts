import { Graph, layout } from "@dagrejs/dagre";
import type { EndpointRef, Relation } from "../../lib/api";

/** Plumbing every workload has; hidden by default so the graph shows architecture, not noise. */
export const SUPPORTING_KINDS = new Set(["ConfigMap", "Secret", "ServiceAccount", "discovery.k8s.io/EndpointSlice"]);
export const NODE_W = 190;
export const NODE_H = 52;

export interface GraphNode {
  key: string;
  ref: EndpointRef;
  x: number;
  y: number;
}

export interface GraphEdge {
  id: string;
  source: string;
  target: string;
  relation: Relation;
}

/** `<kind>/<namespace or ->/<name>`, where kind may itself contain one "/" (group). */
export function kindOfKey(key: string): string {
  return key.split("/").slice(0, -2).join("/");
}

/**
 * Turns relations into positioned nodes and edges. Left-to-right, because every relation points
 * from dependent to dependency: Ingress → Service → Pod → Node reads in dependency order.
 */
export function buildGraph(relations: Relation[], showSupporting: boolean): { nodes: GraphNode[]; edges: GraphEdge[] } {
  const keep = (r: EndpointRef) => showSupporting || !SUPPORTING_KINDS.has(r.kind ?? kindOfKey(r.key));
  const refs = new Map<string, EndpointRef>();
  const edges = new Map<string, GraphEdge>();
  for (const r of relations) {
    if (!keep(r.from) || !keep(r.to)) continue;
    for (const end of [r.from, r.to]) {
      if (!refs.has(end.key) || (end.resolved && !refs.get(end.key)!.resolved)) refs.set(end.key, end);
    }
    const id = `${r.from.key}|${r.rel_type}|${r.to.key}`;
    edges.set(id, { id, source: r.from.key, target: r.to.key, relation: r });
  }

  const g = new Graph();
  g.setGraph({ rankdir: "LR", nodesep: 12, ranksep: 44, marginx: 8, marginy: 8 });
  g.setDefaultEdgeLabel(() => ({}));
  for (const key of refs.keys()) g.setNode(key, { width: NODE_W, height: NODE_H });
  for (const e of edges.values()) g.setEdge(e.source, e.target);
  layout(g);

  const nodes = [...refs.entries()].map(([key, ref]) => {
    const p = g.node(key) as { x: number; y: number };
    return { key, ref, x: p.x - NODE_W / 2, y: p.y - NODE_H / 2 };
  });
  return { nodes, edges: [...edges.values()] };
}
