import { useQuery } from "@tanstack/react-query";
import { Suspense, lazy, useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { api, qs, type EndpointRef, type EntitySummary, type Page, type Relation, type RelationSet } from "../../lib/api";
import { BASIS_HELP } from "../../lib/format";
import { BasisMark, Empty, ErrorState, HealthMark, KindLabel, Loading, PageHead } from "../../design-system";
import { ImpactList, useImpact } from "./Impact";

const TopologyGraph = lazy(() => import("./TopologyGraph"));

type Selection = { node: EndpointRef } | { edge: Relation } | null;

/** Container: namespace graph + inspector. Shared by the Topology page and the resource Graph tab. */
export function GraphView({ relations, root }: { relations: Relation[]; root?: EndpointRef }) {
  const [params, setParams] = useSearchParams();
  const showSupporting = params.get("supporting") === "1";
  const [selected, setSelected] = useState<Selection>(null);
  // Impact overlay: of the explicit root (resource page) or of the selected node.
  const [impactOf, setImpactOf] = useState<EndpointRef | null>(null);
  const impact = useImpact(impactOf?.id ?? null);
  const affected = useMemo(
    () => (impact.data ? new Set(impact.data.affected.map((a) => a.entity.key)) : undefined),
    [impact.data],
  );

  function toggle(key: string, on: boolean) {
    const next = new URLSearchParams(params);
    if (on) next.set(key, "1");
    else next.delete(key);
    setParams(next, { replace: true });
  }

  return (
    <div className="topo">
      <div className="toolbar">
        <label className="muted">
          <input type="checkbox" checked={showSupporting} onChange={(e) => toggle("supporting", e.target.checked)} /> Show ConfigMaps,
          Secrets, ServiceAccounts, EndpointSlices
        </label>
        {root && !impactOf && <button className="btn" onClick={() => setImpactOf(root)}>Show impact of this resource</button>}
        {impactOf && (
          <button className="btn btn-quiet" onClick={() => setImpactOf(null)}>Clear impact overlay</button>
        )}
        {!selected && <span className="faint">Click a resource to inspect it, or a line for its evidence.</span>}
        <span className="topo-legend" aria-label="Line legend">
          {(["confirmed", "declared", "observed", "inferred"] as const).map((b) => (
            <span key={b} title={BASIS_HELP[b]}><BasisMark basis={b} /></span>
          ))}
        </span>
      </div>
      <div className={selected ? "topo-body topo-body-open" : "topo-body"}>
        <Suspense fallback={<Loading rows={6} />}>
          <TopologyGraph
            relations={relations}
            showSupporting={showSupporting}
            rootKey={impactOf?.key ?? root?.key}
            affected={affected}
            onSelectNode={(node) => setSelected({ node })}
            onSelectEdge={(edge) => setSelected({ edge })}
          />
        </Suspense>
        {selected && (
        <aside className="topo-inspector" aria-label="Selection">
          <button className="btn btn-quiet topo-inspector-close" aria-label="Close" onClick={() => setSelected(null)}>×</button>
          {selected && "node" in selected && (
            <>
              <h2><KindLabel kind={selected.node.kind ?? ""} /></h2>
              <p className="topo-inspector-name">
                {selected.node.health && <HealthMark health={selected.node.health} label />}
                <br />
                {selected.node.id ? <Link to={`/entities/${selected.node.id}`}>{selected.node.namespace ? `${selected.node.namespace}/` : ""}{selected.node.name}</Link> : <span className="mono">{selected.node.key}</span>}
              </p>
              {selected.node.id ? (
                impactOf?.key === selected.node.key ? (
                  <ImpactList id={selected.node.id} compact />
                ) : (
                  <button className="btn btn-primary" onClick={() => setImpactOf(selected.node)}>What depends on this?</button>
                )
              ) : (
                <p className="muted">Not in inventory: {selected.node.key.startsWith("Secret/") ? "HomeOps never reads Secrets." : "referenced but not discovered."}</p>
              )}
            </>
          )}
          {selected && "edge" in selected && (
            <>
              <h2 className="mono">{selected.edge.rel_type}</h2>
              <p>
                {selected.edge.from.name} → {selected.edge.to.name}
                <br />
                <BasisMark basis={selected.edge.basis} />
              </p>
              <p className="muted">{BASIS_HELP[selected.edge.basis]}</p>
              <ul className="evidence-list">
                {selected.edge.evidence.map((ev, i) => (
                  <li key={i}>
                    <span className="mono">{ev.rule_id}</span> <span className="faint">({ev.basis})</span>
                    {Object.keys(ev.detail).length > 0 && <pre className="json">{JSON.stringify(ev.detail, null, 1)}</pre>}
                  </li>
                ))}
              </ul>
            </>
          )}
        </aside>
        )}
      </div>
    </div>
  );
}

export function Topology() {
  const [params, setParams] = useSearchParams();
  const namespace = params.get("namespace") ?? "";
  const namespaces = useQuery({
    queryKey: ["entities", { kind: "Namespace" }],
    queryFn: () => api<Page<EntitySummary>>(`/entities${qs({ kind: "Namespace", limit: 200 })}`),
  });
  const graph = useQuery({
    queryKey: ["graph", namespace],
    queryFn: () => api<RelationSet>(`/graph${qs({ namespace })}`),
    enabled: namespace !== "",
  });

  return (
    <>
      <PageHead eyebrow="Explore" title="Topology">
        <select
          aria-label="Namespace"
          value={namespace}
          onChange={(e) => {
            const next = new URLSearchParams(params);
            next.set("namespace", e.target.value);
            setParams(next, { replace: true });
          }}
        >
          <option value="" disabled>Choose a namespace…</option>
          {namespaces.data?.items.map((n) => <option key={n.id} value={n.name}>{n.name}</option>)}
        </select>
      </PageHead>
      {namespace === "" && <Empty title="Pick a namespace">The graph shows every relationship touching it, including cluster-scoped neighbours such as Nodes and volumes.</Empty>}
      {graph.isPending && namespace !== "" && <Loading rows={6} />}
      {graph.isError && <ErrorState error={graph.error} />}
      {graph.data && graph.data.relations.length === 0 && (
        <Empty title="No relationships in this namespace">HomeOps found resources here but no references or runtime links between them.</Empty>
      )}
      {graph.data && graph.data.relations.length > 0 && (
        <>
          {graph.data.truncated && <div className="banner" role="status">Showing the first 1000 relationships.</div>}
          <GraphView key={namespace} relations={graph.data.relations} />
        </>
      )}
    </>
  );
}
