import { useInfiniteQuery } from "@tanstack/react-query";
import { useSearchParams } from "react-router";
import { api, qs, type Change, type Page } from "../../lib/api";
import { shortValue } from "../../lib/format";
import { Empty, EntityLink, ErrorState, KindLabel, Loading, PageHead, TimeAgo } from "../../design-system";

function Diff({ c }: { c: Change }) {
  const fields = (c.change === "recreated" ? c.diff["fields"] : c.diff) as Record<string, { from: unknown; to: unknown }> | undefined;
  const entries = Object.entries(fields ?? {});
  return (
    <div>
      {c.change === "recreated" && <div className="muted">New incarnation (UID changed)</div>}
      {entries.map(([field, d]) => (
        <div key={field}>
          <span className="mono">{field}</span>: <span className="diff-from mono">{shortValue(d.from)}</span> →{" "}
          <span className="diff-to mono">{shortValue(d.to)}</span>
        </div>
      ))}
    </div>
  );
}

export function ChangeList({ path, showEntity }: { path: string; showEntity: boolean }) {
  const q = useInfiniteQuery({
    queryKey: ["changes", path],
    queryFn: ({ pageParam }) => api<Page<Change, number>>(`${path}${path.includes("?") ? "&" : "?"}${qs({ before: pageParam, limit: 50 }).slice(1)}`),
    initialPageParam: null as number | null,
    getNextPageParam: (last) => last.next_cursor,
  });
  if (q.isPending) return <Loading />;
  if (q.isError) return <ErrorState error={q.error} />;
  const items = q.data.pages.flatMap((p) => p.items);
  if (items.length === 0) return <Empty title="No changes recorded">Changes appear when tracked fields (images, replicas, ports, selectors…) change.</Empty>;
  return (
    <>
      {items.map((c) => (
        <div key={c.id} className="change">
          <TimeAgo iso={c.at} />
          <span className="badge">{c.change}</span>
          <div>
            {showEntity && (
              <div><KindLabel kind={c.entity.kind} /> · <EntityLink e={c.entity} /></div>
            )}
            <Diff c={c} />
          </div>
        </div>
      ))}
      {q.hasNextPage && <p><button className="btn" onClick={() => q.fetchNextPage()}>Load more</button></p>}
    </>
  );
}

const CHANGE_TYPES = ["updated", "recreated", "deleted", "restored", "created"] as const;
// `created` floods the feed after first discovery, so the default view omits it.
const DEFAULT_TYPES = "updated,recreated,deleted,restored";

export function ChangesFeed() {
  const [params, setParams] = useSearchParams();
  const types = params.get("change") ?? DEFAULT_TYPES;
  return (
    <>
      <PageHead eyebrow="Explore" title="Changes">
        <select aria-label="Change type" value={types} onChange={(e) => setParams(e.target.value === DEFAULT_TYPES ? {} : { change: e.target.value }, { replace: true })}>
          <option value={DEFAULT_TYPES}>All except newly discovered</option>
          <option value={CHANGE_TYPES.join(",")}>Everything</option>
          {CHANGE_TYPES.map((t) => <option key={t} value={t}>Only {t}</option>)}
        </select>
      </PageHead>
      <ChangeList path={`/changes${qs({ change: types })}`} showEntity />
    </>
  );
}
