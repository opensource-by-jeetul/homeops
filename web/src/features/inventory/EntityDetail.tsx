import { useQuery } from "@tanstack/react-query";
import { NavLink, useParams, useSearchParams } from "react-router";
import { api, qs, type Entity, type RelationSet } from "../../lib/api";
import { absoluteTime, shortValue } from "../../lib/format";
import { ErrorState, HealthMark, KindLabel, Loading, PageHead, StaleBadge, TimeAgo } from "../../design-system";
import { ChangeList } from "./Changes";
import { RelationList } from "./Relations";
import { ImpactList } from "../topology/Impact";
import { GraphView } from "../topology/Topology";

type Tab = "overview" | "relations" | "graph" | "impact" | "changes";

export function EntityDetail() {
  const { id = "" } = useParams();
  const [params, setParams] = useSearchParams();
  const tab = (params.get("tab") as Tab) ?? "overview";
  const depth = Number(params.get("depth") ?? "1");

  // Live updates (SSE) invalidate these queries; no polling needed.
  const entity = useQuery({ queryKey: ["entity", id], queryFn: () => api<Entity>(`/entities/${id}`) });
  const relDepth = tab === "graph" ? 2 : depth;
  const relations = useQuery({
    queryKey: ["relations", id, relDepth],
    queryFn: () => api<RelationSet>(`/entities/${id}/relations${qs({ depth: relDepth })}`),
    enabled: tab === "relations" || tab === "graph",
  });

  if (entity.isPending) return <Loading rows={6} />;
  if (entity.isError) return <ErrorState error={entity.error} />;
  const e = entity.data;
  const tabLink = (t: Tab, label: string) => (
    <NavLink to={`?tab=${t}`} className={() => (tab === t ? "active" : "")} replace>{label}</NavLink>
  );

  return (
    <>
      <PageHead eyebrow={e.namespace ? `${e.provider} › ${e.namespace}` : e.provider} title={<>{e.name}</>}>
        <span style={{ display: "flex", gap: 12, alignItems: "center" }}>
          <KindLabel kind={e.kind} />
          <HealthMark health={e.health} label />
        </span>
      </PageHead>
      {e.stale && (
        <div className="banner banner-stale" role="status">
          <StaleBadge lastSeen={e.last_seen_at} />
          <span>The provider is disconnected. This is the last-known state, not live data.</span>
        </div>
      )}
      {e.deleted_at && <div className="banner" role="status">Deleted {absoluteTime(e.deleted_at)}. History is retained.</div>}

      <nav className="tabs" aria-label="Resource sections">
        {tabLink("overview", "Overview")}
        {tabLink("relations", "Relations")}
        {tabLink("graph", "Graph")}
        {tabLink("impact", "Impact")}
        {tabLink("changes", "Changes")}
      </nav>

      {tab === "overview" && (
        <div className="split">
          <section aria-label="Attributes">
            <dl className="kv">
              {Object.entries(e.attributes).map(([k, v]) => (
                <AttrRow key={k} k={k} v={v} />
              ))}
            </dl>
          </section>
          <aside>
            <h2>Identity</h2>
            <dl className="kv">
              <dt>Key</dt><dd className="mono">{e.natural_key}</dd>
              <dt>Incarnation</dt><dd className="mono">{e.incarnation ?? "—"}</dd>
              <dt>First seen</dt><dd><TimeAgo iso={e.first_seen_at} /></dd>
              <dt>Last seen</dt><dd><TimeAgo iso={e.last_seen_at} /></dd>
            </dl>
            <h2 className="section">Labels</h2>
            {Object.keys(e.labels).length === 0 ? <p className="faint">None</p> :
              Object.entries(e.labels).map(([k, v]) => <span key={k} className="label-chip">{k}={v}</span>)}
          </aside>
        </div>
      )}

      {tab === "relations" && (
        <>
          <div className="toolbar">
            <label className="muted">Depth{" "}
              <select value={depth} onChange={(ev) => setParams({ tab: "relations", depth: ev.target.value }, { replace: true })}>
                <option value="1">1 hop</option><option value="2">2 hops</option><option value="3">3 hops</option>
              </select>
            </label>
            {relations.data?.truncated && <span className="badge">truncated at 500 edges</span>}
          </div>
          {relations.isPending && <Loading />}
          {relations.isError && <ErrorState error={relations.error} />}
          {relations.data && <RelationList selfKey={e.natural_key} relations={relations.data.relations} />}
        </>
      )}

      {tab === "graph" && (
        <>
          {relations.isPending && <Loading />}
          {relations.isError && <ErrorState error={relations.error} />}
          {relations.data && relations.data.relations.length === 0 && <p className="muted">No relationships recorded.</p>}
          {relations.data && relations.data.relations.length > 0 && (
            <GraphView
              relations={relations.data.relations}
              root={{ key: e.natural_key, id: e.id, kind: e.kind, name: e.name, namespace: e.namespace, health: e.health, resolved: true }}
            />
          )}
        </>
      )}

      {tab === "impact" && (
        <>
          <p className="muted">Resources that depend on this one, directly or transitively, and may be affected if it fails.</p>
          <ImpactList id={id} />
        </>
      )}

      {tab === "changes" && <ChangeList path={`/entities/${id}/changes`} showEntity={false} />}
    </>
  );
}

function AttrRow({ k, v }: { k: string; v: unknown }) {
  const complex = v !== null && typeof v === "object" && !(Array.isArray(v) && v.every((x) => typeof x === "string"));
  return (
    <>
      <dt>{k.replaceAll("_", " ")}</dt>
      <dd>{complex ? <pre className="json">{JSON.stringify(v, null, 2)}</pre> : <span className="mono">{shortValue(v)}</span>}</dd>
    </>
  );
}
