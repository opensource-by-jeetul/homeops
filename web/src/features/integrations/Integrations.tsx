import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";
import { api, type McpStatus, type Token } from "../../lib/api";
import { absoluteTime } from "../../lib/format";
import { Empty, ErrorState, Loading, PageHead, TimeAgo } from "../../design-system";

const SCOPE_HELP: Record<string, string> = {
  "inventory:read": "Read inventory, relationships, changes and discovery status. Enough for AI agents.",
  "audit:read": "Read the audit log.",
  "tokens:manage": "Create and revoke tokens. Do not give this to agents.",
};

function CreateToken({ scopes }: { scopes: string[] }) {
  const qc = useQueryClient();
  const [secret, setSecret] = useState<string | null>(null);
  const create = useMutation({
    mutationFn: (body: { name: string; scopes: string[]; expires_in_days: number | null }) =>
      api<{ id: string; token: string }>("/tokens", { method: "POST", body: JSON.stringify(body) }),
    onSuccess: (r) => {
      setSecret(r.token);
      qc.invalidateQueries({ queryKey: ["tokens"] });
    },
  });

  function submit(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    const f = new FormData(e.currentTarget);
    const days = Number(f.get("expires"));
    create.mutate({ name: String(f.get("name")).trim(), scopes: f.getAll("scope").map(String), expires_in_days: days > 0 ? days : null });
    e.currentTarget.reset();
  }

  return (
    <section className="section" aria-labelledby="new-token">
      <h2 id="new-token">New token</h2>
      {secret && (
        <div className="banner" role="status">
          <div>
            <strong>Copy this token now. It is not shown again.</strong>
            <div className="secret mono">{secret}</div>
            <button className="btn" onClick={() => navigator.clipboard.writeText(secret)}>Copy</button>{" "}
            <button className="btn btn-quiet" onClick={() => setSecret(null)}>Done</button>
          </div>
        </div>
      )}
      <form className="toolbar" onSubmit={submit} style={{ alignItems: "flex-start" }}>
        <label className="field">Name<input className="input" name="name" required maxLength={64} placeholder="claude-code-laptop" /></label>
        <fieldset className="field" style={{ border: 0, padding: 0 }}>
          <legend>Scopes</legend>
          {scopes.map((s) => (
            <label key={s} title={SCOPE_HELP[s]} style={{ display: "block" }}>
              <input type="checkbox" name="scope" value={s} defaultChecked={s === "inventory:read"} /> <span className="mono">{s}</span>
            </label>
          ))}
        </fieldset>
        <label className="field">Expires
          <select name="expires" defaultValue="90">
            <option value="30">in 30 days</option><option value="90">in 90 days</option><option value="365">in 1 year</option><option value="0">never</option>
          </select>
        </label>
        <button className="btn btn-primary" disabled={create.isPending} style={{ alignSelf: "flex-end" }}>Create token</button>
      </form>
      {create.isError && <ErrorState error={create.error} />}
    </section>
  );
}

function Tokens() {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: ["tokens"], queryFn: () => api<{ items: Token[]; scopes: string[] }>("/tokens") });
  const revoke = useMutation({
    mutationFn: (id: string) => api(`/tokens/${id}`, { method: "DELETE" }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["tokens"] }),
  });
  if (q.isPending) return <Loading />;
  if (q.isError) return <ErrorState error={q.error} />;
  return (
    <>
      <h2 className="section">API tokens</h2>
      {q.data.items.length === 0 ? (
        <Empty title="No tokens yet">Create one to connect an MCP client or script.</Empty>
      ) : (
        <table className="table">
          <thead><tr><th>Name</th><th>Scopes</th><th>Created</th><th>Last used</th><th>Expires</th><th /></tr></thead>
          <tbody>
            {q.data.items.map((t) => {
              const expired = t.expires_at !== null && new Date(t.expires_at) < new Date();
              return (
                <tr key={t.id} className={t.revoked_at || expired ? "row-stale" : undefined}>
                  <td>{t.name}</td>
                  <td className="mono">{t.scopes.join(" ")}</td>
                  <td><TimeAgo iso={t.created_at} /></td>
                  <td>{t.last_used_at ? <TimeAgo iso={t.last_used_at} /> : <span className="faint">never</span>}</td>
                  <td>{t.expires_at ? absoluteTime(t.expires_at) : <span className="faint">never</span>}</td>
                  <td>
                    {t.revoked_at ? <span className="badge">revoked</span> : expired ? <span className="badge">expired</span> : (
                      <button className="btn btn-quiet" disabled={revoke.isPending}
                        onClick={() => confirm(`Revoke "${t.name}"? Clients using it stop working immediately.`) && revoke.mutate(t.id)}>Revoke</button>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      {revoke.isError && <ErrorState error={revoke.error} />}
      <CreateToken scopes={q.data.scopes} />
    </>
  );
}

export function Integrations() {
  const mcp = useQuery({ queryKey: ["mcp"], queryFn: () => api<McpStatus>("/mcp/status") });
  const url = `${window.location.origin}${mcp.data?.endpoint ?? "/mcp"}`;
  return (
    <>
      <PageHead eyebrow="Integrations" title="MCP & tokens" />
      {mcp.isError && <ErrorState error={mcp.error} />}
      {mcp.data && (
        <div className="split">
          <section aria-labelledby="mcp-tools">
            <h2 id="mcp-tools">MCP tools</h2>
            <table className="table">
              <thead><tr><th>Tool</th><th>Scope</th><th>Description</th></tr></thead>
              <tbody>
                {mcp.data.tools.map((t) => (
                  <tr key={t.name}><td className="mono">{t.name}</td><td className="mono">{t.required_scope}</td><td className="muted">{t.description}</td></tr>
                ))}
              </tbody>
            </table>
          </section>
          <aside>
            <h2>Connect</h2>
            <dl className="kv">
              <dt>Endpoint</dt><dd className="mono">{url}</dd>
              <dt>Transport</dt><dd>{mcp.data.transport}</dd>
              <dt>Auth</dt><dd>{mcp.data.auth}</dd>
            </dl>
            <p className="muted">Claude Code, Streamable HTTP:</p>
            <pre className="json">{`claude mcp add --transport http homeops ${url} \\\n  --header "Authorization: Bearer $HOMEOPS_TOKEN"`}</pre>
            <p className="muted">Stdio clients, through the bundled proxy:</p>
            <pre className="json">{`homeops mcp proxy --url ${url}\n# token from HOMEOPS_TOKEN`}</pre>
          </aside>
        </div>
      )}
      <Tokens />
    </>
  );
}
