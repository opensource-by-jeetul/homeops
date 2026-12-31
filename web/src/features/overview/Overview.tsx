import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import { api, type Health, type Overview as OverviewData } from "../../lib/api";
import { Empty, EntityLink, ErrorState, HealthMark, KindLabel, Loading, PageHead, StaleBadge, TimeAgo } from "../../design-system";

const HEALTH_ORDER: Health[] = ["critical", "warning", "ok", "unknown"];
const HEALTH_VAR: Record<Health, string> = { ok: "var(--ok)", warning: "var(--warning)", critical: "var(--critical)", unknown: "var(--unknown)" };

export function Overview() {
  const q = useQuery({ queryKey: ["overview"], queryFn: () => api<OverviewData>("/overview"), refetchInterval: 15_000 });
  if (q.isPending) return <><PageHead eyebrow="Overview" title="Infrastructure" /><Loading /></>;
  if (q.isError) return <ErrorState error={q.error} />;
  const d = q.data;

  if (d.providers.length === 0) {
    return (
      <>
        <PageHead eyebrow="Overview" title="Infrastructure" />
        <Empty title="Nothing discovered yet">
          HomeOps found no Kubernetes configuration. Run it inside a cluster with the provided RBAC manifests, or set
          <code> KUBECONFIG</code> and restart. See <code>docs/install.md</code>.
        </Empty>
      </>
    );
  }

  const total = HEALTH_ORDER.reduce((n, h) => n + (d.health[h] ?? 0), 0) || 1;
  const disconnected = d.providers.filter((p) => !p.connected);

  return (
    <>
      <PageHead eyebrow="Overview" title="Infrastructure" />

      {disconnected.map((p) => (
        <div key={p.id} className="banner banner-stale" role="status">
          <strong>{p.name} is disconnected.</strong>
          <span className="muted">
            Showing last-known state. {p.last_error} · last connected <TimeAgo iso={p.last_connected_at} />
          </span>
        </div>
      ))}

      <div className="figures">
        <Figure value={d.entities} label="resources" to="/inventory" />
        <Figure value={d.namespaces} label="namespaces" to="/inventory?kind=Namespace" />
        <Figure value={d.health.critical ?? 0} label="critical" to="/inventory?health=critical" />
        <Figure value={d.health.warning ?? 0} label="warning" to="/inventory?health=warning" />
        <Figure value={d.changes_24h} label="changes · 24h" to="/changes" />
      </div>

      <div className="health-bar" role="img" aria-label={HEALTH_ORDER.map((h) => `${d.health[h] ?? 0} ${h}`).join(", ")}>
        {HEALTH_ORDER.map((h) => (
          <span key={h} style={{ width: `${((d.health[h] ?? 0) / total) * 100}%`, background: HEALTH_VAR[h] }} />
        ))}
      </div>
      <p className="faint" style={{ fontSize: "var(--text-xs)", margin: 0 }}>
        Unknown = HomeOps watches the resource's metadata but has no health rule for its kind.
      </p>

      <div className="split section">
        <section aria-labelledby="attention">
          <h2 id="attention">Needs attention</h2>
          {d.attention.length === 0 ? (
            <Empty title="Nothing is critical or warning">Every resource with a health rule reports healthy.</Empty>
          ) : (
            <table className="table">
              <thead><tr><th>Health</th><th>Kind</th><th>Resource</th><th>Seen</th></tr></thead>
              <tbody>
                {d.attention.map((e) => (
                  <tr key={e.id} className={e.stale ? "row-stale" : undefined}>
                    <td><HealthMark health={e.health} label /></td>
                    <td><KindLabel kind={e.kind} /></td>
                    <td><EntityLink e={e} /> {e.stale && <StaleBadge lastSeen={e.last_seen_at} />}</td>
                    <td><TimeAgo iso={e.last_seen_at} /></td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </section>

        <section aria-labelledby="kinds">
          <h2 id="kinds">By kind</h2>
          <table className="table">
            <thead><tr><th>Kind</th><th className="num">Count</th><th className="num">Unhealthy</th></tr></thead>
            <tbody>
              {d.kinds.map((k) => (
                <tr key={k.kind}>
                  <td><Link to={`/inventory?kind=${encodeURIComponent(k.kind)}`}><KindLabel kind={k.kind} /></Link></td>
                  <td className="num">{k.count}</td>
                  <td className="num">{k.critical + k.warning || <span className="faint">0</span>}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
      </div>
    </>
  );
}

function Figure({ value, label, to }: { value: number; label: string; to: string }) {
  return (
    <Link to={to} className="figure" style={{ textDecoration: "none" }}>
      <div className={`figure-value${value === 0 ? " faint" : ""}`}>{value}</div>
      <div className="figure-label">{label}</div>
    </Link>
  );
}
