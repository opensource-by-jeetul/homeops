// Lazy-loaded (React Flow + dagre stay out of the main bundle).
import { Background, Controls, Handle, MiniMap, Position, ReactFlow, useReactFlow, useViewportStore, type Edge, type Node, type NodeProps } from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import { useEffect, useMemo } from "react";
import type { EndpointRef, Relation } from "../../lib/api";
import { splitKind } from "../../lib/format";
import { HealthMark } from "../../design-system";
import { buildGraph } from "./layout";

type Mark = "root" | "affected" | "dim" | undefined;
type EntityNode = Node<{ ref: EndpointRef; mark: Mark }, "entity">;

function EntityNodeView({ data }: NodeProps<EntityNode>) {
  const { ref, mark } = data;
  const kind = splitKind(ref.kind ?? ref.key.split("/").slice(0, -2).join("/")).short;
  return (
    <div className={`topo-node${ref.resolved ? "" : " topo-node-ghost"}${mark ? ` topo-node-${mark}` : ""}`} title={ref.key}>
      <Handle type="target" position={Position.Left} isConnectable={false} />
      <div className="topo-node-kind">
        {ref.health ? <HealthMark health={ref.health} /> : null} {kind}
        {!ref.resolved && <span className="faint"> · not verified</span>}
      </div>
      <div className="topo-node-name">{ref.name ?? ref.key}</div>
      <Handle type="source" position={Position.Right} isConnectable={false} />
    </div>
  );
}

const nodeTypes = { entity: EntityNodeView };
const FIT = { maxZoom: 1.1, padding: 0.08 };

/** Re-fit when the canvas width changes (inspector opened/closed, window resized). */
function FitOnResize() {
  const width = useViewportStore((s) => s.width);
  const { fitView } = useReactFlow();
  useEffect(() => {
    if (width > 0) void fitView(FIT);
  }, [width, fitView]);
  return null;
}

interface Props {
  relations: Relation[];
  showSupporting: boolean;
  rootKey?: string;
  /** Keys of entities affected by the root failing; everything else is dimmed. */
  affected?: Set<string>;
  onSelectNode: (ref: EndpointRef) => void;
  onSelectEdge: (relation: Relation) => void;
}

/** Presentational: positions come from `buildGraph`; nodes are not draggable. */
export default function TopologyGraph({ relations, showSupporting, rootKey, affected, onSelectNode, onSelectEdge }: Props) {
  const { nodes, edges } = useMemo(() => {
    const g = buildGraph(relations, showSupporting);
    const mark = (key: string): Mark =>
      key === rootKey ? "root" : affected ? (affected.has(key) ? "affected" : "dim") : undefined;
    const nodes: EntityNode[] = g.nodes.map((n) => ({
      id: n.key,
      type: "entity",
      position: { x: n.x, y: n.y },
      data: { ref: n.ref, mark: mark(n.key) },
    }));
    const edges: Edge[] = g.edges.map((e) => {
      const lit = !affected || ((affected.has(e.source) || e.source === rootKey) && (affected.has(e.target) || e.target === rootKey));
      return {
        id: e.id,
        source: e.source,
        target: e.target,
        className: `topo-edge basis-${e.relation.basis}${lit ? "" : " topo-edge-dim"}`,
        ariaLabel: `${e.relation.rel_type} (${e.relation.basis})`,
        data: { relation: e.relation },
      };
    });
    return { nodes, edges };
  }, [relations, showSupporting, rootKey, affected]);

  return (
    <div className="topo-canvas">
      <ReactFlow
        nodes={nodes}
        edges={edges}
        nodeTypes={nodeTypes}
        nodesDraggable={false}
        nodesConnectable={false}
        fitView
        fitViewOptions={FIT}
        minZoom={0.1}
        onNodeClick={(_, n) => onSelectNode((n as EntityNode).data.ref)}
        onEdgeClick={(_, e) => onSelectEdge((e.data as { relation: Relation }).relation)}
        proOptions={{ hideAttribution: true }}
      >
        <Background gap={24} size={1} />
        <Controls showInteractive={false} position="top-left" />
        <MiniMap pannable zoomable position="bottom-left" />
        <FitOnResize />
      </ReactFlow>
    </div>
  );
}
