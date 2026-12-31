import { useQuery } from "@tanstack/react-query";
import { api, type DiscoveryStatus, type KindState } from "../../lib/api";
import { Empty, ErrorState, KindLabel, Loading, PageHead, TimeAgo } from "../../design-system";

const STATE_ORDER: Record<KindState["state"], number> = { error: 0, forbidden: 1, syncing: 2, synced: 3 };

export function Discovery() {
  const q = useQuery({ queryKey: ["discovery"], queryFn: () => api<DiscoveryStatus>("/discovery"), refetchInterval: 10_000 });
  if (q.isPending) return <><PageHead eyebrow="Explore" title="Discovery" /><Loading /></>;
  if (q.isError) return <ErrorState error={q.error} />;

  return (
    <>
      <PageHead eyebrow="Explore" title="Discovery">
        <span className="muted">
          {Object.entries(q.data.kinds_by_state).map(([s, n]) => `${n} ${s}`).join(" · ")}
        </span>
      </PageHead>
      {q.data.providers.length === 0 && <Empty title="No providers configured">HomeOps has no Kubernetes access yet.</Empty>}
      {q.data.providers.map((p) => {
        const kinds = Object.entries(p.kind_status).sort(
          ([a, x], [b, y]) => STATE_ORDER[x.state] - STATE_ORDER[y.state] || a.localeCompare(b),
        );
        return (
          <section key={p.id} className="section" aria-labelledby={`p-${p.id}`}>
            <h2 id={`p-${p.id}`}>
              {p.name} <span className="badge">{p.kind}</span>{" "}
              <span className={`badge ${p.connected ? "badge-accent" : "badge-critical"}`}>{p.connected ? "connected" : "disconnected"}</span>
            </h2>
            {p.last_error && !p.connected && <div className="banner banner-error" role="status">{p.last_error}</div>}
            <table className="table">
              <thead>
                <tr><th>Kind</th><th>State</th><th className="num">Listed</th><th className="num">In inventory</th><th>Updated</th><th>Detail</th></tr>
              </thead>
              <tbody>
                {kinds.map(([kind, s]) => (
                  <tr key={kind}>
                    <td><KindLabel kind={kind} /></td>
                    <td><span className={`badge${s.state === "error" ? " badge-critical" : ""}`}>{s.state}</span></td>
                    <td className="num">{s.state === "synced" ? s.count : "—"}</td>
                    <td className="num">{p.inventory_counts[kind] ?? 0}</td>
                    <td><TimeAgo iso={s.at} /></td>
                    <td className="muted" style={{ maxWidth: 420 }}>
                      {s.state === "forbidden" && "No RBAC permission — grant list/watch to include this kind."}
                      {s.state === "error" && s.reason}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </section>
        );
      })}
    </>
  );
}
