import { Link } from "react-router";
import type { EndpointRef, Relation } from "../../lib/api";
import { groupRelations } from "../../lib/format";
import { BasisMark, Empty, HealthMark, KindLabel, TimeAgo } from "../../design-system";

function Endpoint({ r }: { r: EndpointRef }) {
  if (!r.resolved || !r.id) {
    const secret = r.key.startsWith("Secret/");
    return (
      <span title={r.key}>
        <span className="mono">{r.key}</span>{" "}
        <span className="badge" title={secret ? "HomeOps never reads Secrets, so existence is not verified" : "Not present in inventory"}>
          {secret ? "not verified" : "unresolved"}
        </span>
      </span>
    );
  }
  return (
    <span>
      <HealthMark health={r.health ?? "unknown"} /> <KindLabel kind={r.kind ?? ""} />{" "}
      <Link to={`/entities/${r.id}`}>
        {r.namespace && <span className="faint">{r.namespace}/</span>}
        {r.name}
      </Link>
    </span>
  );
}

/** Presentational: relations grouped by type and direction, each with basis + evidence. */
export function RelationList({ selfKey, relations }: { selfKey: string; relations: Relation[] }) {
  if (relations.length === 0) {
    return <Empty title="No relationships recorded">HomeOps found no API references or runtime observations involving this resource.</Empty>;
  }
  return (
    <>
      {groupRelations(selfKey, relations).map((g) => (
        <section key={g.title} className="rel-group">
          <h2 className="mono">{g.title}</h2>
          <table className="table">
            <tbody>
              {g.relations.map((r) => (
                <tr key={`${r.from.key}|${r.to.key}|${r.rel_type}`} className="rel-row">
                  <td>
                    {/* depth > 1: the edge does not touch this resource, so show both ends */}
                    {r.from.key !== selfKey && r.to.key !== selfKey ? (
                      <><Endpoint r={r.from} /> <span className="faint">→</span> <Endpoint r={r.to} /></>
                    ) : (
                      <Endpoint r={g.direction === "out" ? r.to : r.from} />
                    )}
                  </td>
                  <td style={{ width: 130 }}><BasisMark basis={r.basis} /></td>
                  <td>
                    <details className="evidence">
                      <summary>{r.evidence.length} evidence · <TimeAgo iso={r.last_observed_at} /></summary>
                      <ul>
                        {r.evidence.map((e, i) => (
                          <li key={i}>
                            <span className="mono">{e.rule_id}</span> <span className="faint">({e.basis})</span>
                            {Object.keys(e.detail).length > 0 && <pre className="json">{JSON.stringify(e.detail, null, 1)}</pre>}
                          </li>
                        ))}
                      </ul>
                    </details>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
      ))}
    </>
  );
}
