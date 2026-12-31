import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useSearchParams } from "react-router";
import { api, qs, type EntitySummary, type Overview, type Page } from "../../lib/api";
import { Empty, EntityLink, ErrorState, HealthMark, KindLabel, Loading, PageHead, StaleBadge, TimeAgo } from "../../design-system";

const FILTERS = ["kind", "namespace", "q", "health", "label"] as const;

/** Filters live in the URL so every view is shareable and survives reload. */
export function Inventory() {
  const [params, setParams] = useSearchParams();
  const filters = Object.fromEntries(FILTERS.map((k) => [k, params.get(k) ?? ""]));
  const kinds = useQuery({ queryKey: ["overview"], queryFn: () => api<Overview>("/overview") });

  const q = useInfiniteQuery({
    queryKey: ["entities", filters],
    queryFn: ({ pageParam }) => api<Page<EntitySummary>>(`/entities${qs({ ...filters, cursor: pageParam, limit: 100 })}`),
    initialPageParam: null as string | null,
    getNextPageParam: (last) => last.next_cursor,
  });

  function set(key: string, value: string) {
    const next = new URLSearchParams(params);
    if (value) next.set(key, value);
    else next.delete(key);
    setParams(next, { replace: true });
  }

  const items = q.data?.pages.flatMap((p) => p.items) ?? [];
  const filtered = FILTERS.some((k) => filters[k]);

  return (
    <>
      <PageHead eyebrow="Explore" title="Inventory" />
      <form className="toolbar" role="search" onSubmit={(e) => e.preventDefault()}>
        <select aria-label="Kind" value={filters.kind} onChange={(e) => set("kind", e.target.value)}>
          <option value="">All kinds</option>
          {kinds.data?.kinds.map((k) => <option key={k.kind} value={k.kind}>{k.kind} ({k.count})</option>)}
        </select>
        <input className="input" aria-label="Namespace" placeholder="namespace" defaultValue={filters.namespace} onChange={(e) => set("namespace", e.target.value.trim())} />
        <input className="input" aria-label="Name contains" placeholder="name contains…" defaultValue={filters.q} onChange={(e) => set("q", e.target.value)} style={{ minWidth: 220 }} />
        <input className="input mono" aria-label="Label selector" placeholder="label key=value" defaultValue={filters.label} onChange={(e) => set("label", e.target.value.trim())} />
        <select aria-label="Health" value={filters.health} onChange={(e) => set("health", e.target.value)}>
          <option value="">Any health</option>
          <option value="critical">Critical</option>
          <option value="warning">Warning</option>
          <option value="ok">Healthy</option>
          <option value="unknown">Unknown</option>
        </select>
        {filtered && <button type="button" className="btn btn-quiet" onClick={() => setParams({}, { replace: true })}>Clear</button>}
      </form>

      {q.isPending && <Loading rows={8} />}
      {q.isError && <ErrorState error={q.error} />}
      {q.isSuccess && items.length === 0 && (
        <Empty title={filtered ? "No resources match these filters" : "Inventory is empty"}>
          {filtered ? "Loosen a filter or clear them." : "Discovery may still be running — check the Discovery page."}
        </Empty>
      )}
      {items.length > 0 && (
        <table className="table">
          <thead>
            <tr><th style={{ width: 110 }}>Health</th><th>Kind</th><th>Resource</th><th>Labels</th><th>Last seen</th></tr>
          </thead>
          <tbody>
            {items.map((e) => (
              <tr key={e.id} className={e.stale ? "row-stale" : undefined}>
                <td><HealthMark health={e.health} label /></td>
                <td><KindLabel kind={e.kind} /></td>
                <td>
                  <EntityLink e={e} /> {e.stale && <StaleBadge lastSeen={e.last_seen_at} />}
                  {e.deleted_at && <span className="badge">deleted</span>}
                </td>
                <td>
                  {Object.entries(e.labels).slice(0, 3).map(([k, v]) => <span key={k} className="label-chip">{k}={v}</span>)}
                  {Object.keys(e.labels).length > 3 && <span className="faint">+{Object.keys(e.labels).length - 3}</span>}
                </td>
                <td><TimeAgo iso={e.last_seen_at} /></td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {q.hasNextPage && (
        <p><button className="btn" onClick={() => q.fetchNextPage()} disabled={q.isFetchingNextPage}>{q.isFetchingNextPage ? "Loading…" : "Load more"}</button></p>
      )}
    </>
  );
}
