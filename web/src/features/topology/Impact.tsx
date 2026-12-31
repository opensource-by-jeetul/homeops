import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import { api, type Impact } from "../../lib/api";
import { BasisMark, Empty, ErrorState, HealthMark, KindLabel, Loading } from "../../design-system";

export function useImpact(id: string | null | undefined) {
  return useQuery({ queryKey: ["impact", id], queryFn: () => api<Impact>(`/entities/${id}/impact`), enabled: !!id });
}

/** What may be affected if `id` fails, nearest first. */
export function ImpactList({ id, compact = false }: { id: string; compact?: boolean }) {
  const q = useImpact(id);
  if (q.isPending) return <Loading />;
  if (q.isError) return <ErrorState error={q.error} />;
  const items = q.data.affected;
  if (items.length === 0) {
    return <Empty title="Nothing depends on this">No recorded relationship points at it, so its failure affects nothing HomeOps can see.</Empty>;
  }
  const down = items.filter((i) => i.alternatives === 0).length;
  return (
    <>
      <p className="muted">
        {items.length} resource{items.length === 1 ? "" : "s"} may be affected: <strong>{down}</strong> with no alternative,{" "}
        {items.length - down} with other targets still unaffected (likely degraded).
        {q.data.truncated && " Truncated at 300."}
      </p>
      <table className="table">
        <thead>
          <tr><th className="num">Hop</th><th>Resource</th>{!compact && <th>Depends via</th>}<th>Alternatives</th></tr>
        </thead>
        <tbody>
          {items.map((i) => (
            <tr key={i.entity.key}>
              <td className="num">{i.depth}</td>
              <td>
                {i.entity.health && <HealthMark health={i.entity.health} />} <KindLabel kind={i.entity.kind ?? ""} />{" "}
                {i.entity.id ? <Link to={`/entities/${i.entity.id}`}>{i.entity.name}</Link> : <span className="mono">{i.entity.key}</span>}
              </td>
              {!compact && <td><span className="mono">{i.via.rel_type}</span> <BasisMark basis={i.via.basis} /></td>}
              <td>
                {i.alternatives === 0 ? <span className="badge badge-critical">none</span> : <span className="badge">{i.alternatives} unaffected</span>}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </>
  );
}
