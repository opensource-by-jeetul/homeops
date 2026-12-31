import { useInfiniteQuery } from "@tanstack/react-query";
import { api, qs, type AuditEvent } from "../../lib/api";
import { Empty, ErrorState, Loading, PageHead, TimeAgo } from "../../design-system";

const PAGE = 100;

export function Audit() {
  const q = useInfiniteQuery({
    queryKey: ["audit"],
    queryFn: ({ pageParam }) => api<{ items: AuditEvent[] }>(`/audit${qs({ before: pageParam, limit: PAGE })}`),
    initialPageParam: null as number | null,
    getNextPageParam: (last) => (last.items.length === PAGE ? last.items[last.items.length - 1]!.id : null),
  });
  const items = q.data?.pages.flatMap((p) => p.items) ?? [];
  return (
    <>
      <PageHead eyebrow="Integrations" title="Audit log" />
      {q.isPending && <Loading rows={8} />}
      {q.isError && <ErrorState error={q.error} />}
      {q.isSuccess && items.length === 0 && <Empty title="No audit events yet">MCP tool calls, logins and token changes are recorded here.</Empty>}
      {items.length > 0 && (
        <table className="table">
          <thead><tr><th>When</th><th>Actor</th><th>Action</th><th>Target</th><th>Outcome</th><th className="num">ms</th></tr></thead>
          <tbody>
            {items.map((a) => (
              <tr key={a.id}>
                <td><TimeAgo iso={a.at} /></td>
                <td><span className="faint">{a.actor_type}</span> <span className="mono">{a.actor_id?.slice(0, 8) ?? "—"}</span></td>
                <td className="mono">{a.action}</td>
                <td className="mono" title={Object.keys(a.detail).length ? JSON.stringify(a.detail) : undefined}>{a.target ?? "—"}</td>
                <td><span className={a.outcome === "ok" ? "badge" : "badge badge-critical"}>{a.outcome}</span></td>
                <td className="num">{a.duration_ms ?? ""}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {q.hasNextPage && <p><button className="btn" onClick={() => q.fetchNextPage()} disabled={q.isFetchingNextPage}>Load more</button></p>}
    </>
  );
}
