import type { ReactNode } from "react";
import { Link } from "react-router";
import type { Basis, EntitySummary, Health } from "../lib/api";
import { BASIS_HELP, absoluteTime, relativeTime, splitKind } from "../lib/format";

const HEALTH_LABEL: Record<Health, string> = { ok: "Healthy", warning: "Warning", critical: "Critical", unknown: "Unknown" };

/** Health is encoded by shape AND colour (circle/diamond/square/hollow) for colour-blind users. */
export function HealthMark({ health, label = false }: { health: Health; label?: boolean }) {
  return (
    <span className={`health health-${health}`} title={HEALTH_LABEL[health]} aria-label={HEALTH_LABEL[health]}>
      <span className="health-dot" aria-hidden />
      {label && <span>{HEALTH_LABEL[health]}</span>}
    </span>
  );
}

export function BasisMark({ basis }: { basis: Basis }) {
  return (
    <span className={`basis basis-${basis}`} title={BASIS_HELP[basis]}>
      <span className="basis-line" aria-hidden />
      {basis}
      {basis === "inferred" && <span aria-hidden>?</span>}
    </span>
  );
}

export function StaleBadge({ lastSeen }: { lastSeen: string }) {
  return (
    <span className="badge badge-stale" title={`Provider disconnected — last seen ${absoluteTime(lastSeen)}`}>
      stale · {relativeTime(lastSeen)}
    </span>
  );
}

export function KindLabel({ kind }: { kind: string }) {
  const { short, group } = splitKind(kind);
  return (
    <span title={kind}>
      {short}
      {group && <span className="faint"> · {group}</span>}
    </span>
  );
}

export function EntityLink({ e }: { e: Pick<EntitySummary, "id" | "name" | "namespace"> }) {
  return (
    <Link to={`/entities/${e.id}`}>
      {e.namespace && <span className="faint">{e.namespace}/</span>}
      {e.name}
    </Link>
  );
}

export function TimeAgo({ iso }: { iso: string | null | undefined }) {
  return (
    <time dateTime={iso ?? undefined} title={absoluteTime(iso)} className="mono faint">
      {relativeTime(iso)}
    </time>
  );
}

export function PageHead({ eyebrow, title, children }: { eyebrow: string; title: ReactNode; children?: ReactNode }) {
  return (
    <header className="page-head">
      <div>
        <div className="eyebrow">{eyebrow}</div>
        <h1>{title}</h1>
      </div>
      {children}
    </header>
  );
}

export function Empty({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="empty">
      <strong>{title}</strong>
      {children}
    </div>
  );
}

export function Loading({ rows = 4 }: { rows?: number }) {
  return (
    <div aria-busy="true" aria-label="Loading">
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className="skeleton" style={{ width: `${90 - i * 12}%` }} />
      ))}
    </div>
  );
}

export function ErrorState({ error }: { error: unknown }) {
  const msg = error instanceof Error ? error.message : "Unexpected error";
  return (
    <div className="banner banner-error" role="alert">
      <strong>Could not load data.</strong>
      <span>{msg}</span>
    </div>
  );
}
